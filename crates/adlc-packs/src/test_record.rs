//! Whole-file hashes of test files, and ADLC's seal of the run's ticket.
//!
//! - A [`Frozen`] snapshot holds the digests of some files at one moment. A check takes one
//!   before it runs commands and compares after them, so a command that edits a test it runs
//!   cannot prove itself. A file with inline test modules also keeps the digest of those
//!   modules (see [`crate::test_modules`]).
//! - A [`Record`] lists the tests of the run's `test-first` or `base-proof` statement, read
//!   from git at that statement's commit (contract §6, "The tests of test-first"). Later
//!   commits may change those tests; the checks run them as they are.
//! - The ticket seal keeps ADLC's own ticket fields from changing (contract §6).
use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenFile {
    pub path: String,
    pub sha256: String,
    /// The digest of the file's inline test modules. When set, only the modules are frozen.
    pub modules: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frozen {
    pub files: Vec<FrozenFile>,
}
/// The run's saved state is missing or changed: only a restart can repair it.
fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.",
    )
}
/// A read, write or git run failed, but the run state is intact: fix the cause and retry.
fn io_error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Fix the cause that the message names, then call done again.",
    )
}
/// A file error: a missing file or folder is changed state; any other error is I/O.
fn fs_error(message: String, e: &std::io::Error) -> PackError {
    if e.kind() == std::io::ErrorKind::NotFound {
        error(message)
    } else {
        io_error(message)
    }
}
fn hash(top: &Path, path: &str) -> Result<String, PackError> {
    Ok(adlc_evidence::lower_hex(&Sha256::digest(read(top, path)?)))
}
fn read(top: &Path, path: &str) -> Result<Vec<u8>, PackError> {
    adlc_paths::config::read_regular(&top.join(path)).map_err(|e| {
        PackError::new(
            format!("Cannot read the test file `{path}`: {e}."),
            format!("Make `{path}` readable, then call done again."),
        )
    })
}
/// Reads the module files that a file with frozen test modules declares from the working tree.
/// A symlink counts as a file that cannot be read, as it does in Git objects.
/// Reads a file of one version: `None` when the version has no regular file there.
type ReadFile<'a> = dyn Fn(&str) -> Result<Option<Vec<u8>>, String> + 'a;

pub(crate) fn worktree(top: &Path) -> impl Fn(&str) -> Result<Option<Vec<u8>>, String> + '_ {
    move |path| {
        no_symlink(top, path).map_err(|e| e.message)?;
        match adlc_paths::config::read_regular(&top.join(path)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.to_string()),
        }
    }
}
/// Reads the module files that a file with frozen test modules declares from `commit`. A
/// symlink, a submodule or a folder counts as a file that cannot be read.
fn committed<'a>(
    top: &'a Path,
    commit: &'a str,
) -> impl Fn(&str) -> Result<Option<Vec<u8>>, String> + 'a {
    move |path| {
        let entry =
            frozen_git(top, &["ls-tree", "-z", commit, "--", path]).map_err(|e| e.message)?;
        if entry.is_empty() {
            return Ok(None);
        }
        if !entry.starts_with(b"100644 blob ") && !entry.starts_with(b"100755 blob ") {
            return Err(format!("{path} is not a regular file"));
        }
        frozen_git(top, &["cat-file", "blob", &format!("{commit}:{path}")])
            .map(Some)
            .map_err(|e| e.message)
    }
}
pub(crate) fn no_symlink(top: &Path, path: &str) -> Result<(), PackError> {
    let mut full = top.to_path_buf();
    for part in path.split('/') {
        full.push(part);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_symlink() => {
                return Err(error(format!(
                    "Test path `{path}` has a symlink or symlinked parent."
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(fs_error(
                    format!("Cannot inspect test path `{path}`: {e}."),
                    &e,
                ));
            }
        }
    }
    Ok(())
}
/// Freeze each path. A file that a pack's `testModules` rule covers freezes only its test
/// modules. When ADLC cannot parse it, the whole file is frozen.
pub fn freeze(top: &Path, paths: &[String]) -> Result<Frozen, PackError> {
    Ok(Frozen {
        files: paths
            .iter()
            .map(|path| {
                let bytes = read(top, path)?;
                Ok(FrozenFile {
                    path: path.clone(),
                    sha256: adlc_evidence::lower_hex(&Sha256::digest(&bytes)),
                    modules: crate::test_modules::find_in(path, &bytes, &worktree(top))
                        .and_then(|modules| modules.digest(&bytes)),
                })
            })
            .collect::<Result<_, PackError>>()?,
    })
}
/// A deleted test is frozen as absent, so it cannot be restored after proof.
pub(crate) fn freeze_with_deletions(top: &Path, paths: &[String]) -> Result<Frozen, PackError> {
    let mut files = Vec::new();
    for path in paths {
        let sha256 = match std::fs::symlink_metadata(top.join(path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "deleted".into(),
            _ => hash(top, path)?,
        };
        files.push(FrozenFile {
            path: path.clone(),
            sha256,
            modules: None,
        });
    }
    Ok(Frozen { files })
}

fn sealed_ticket(run_dir: &Path) -> Option<Value> {
    let bytes = std::fs::read(run_dir.join("ticket-sealed.json")).ok()?;
    let seal = load_ticket_seal(run_dir).ok()??;
    if seal["sha256"] != adlc_evidence::lower_hex(&Sha256::digest(&bytes)) {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
pub(crate) fn boundary(run_dir: &Path) -> &'static str {
    let existing = sealed_ticket(run_dir).is_some_and(|ticket| {
        ticket["steps"]
            .as_array()
            .is_some_and(|steps| steps.iter().any(|step| step == "base-proof"))
    });
    if existing { "base-proof" } else { "test-first" }
}
impl Frozen {
    /// Refuses when a file of the snapshot changed since it was taken: a command that ran
    /// in between edited it (`what` names the commands).
    pub(crate) fn unchanged(&self, top: &Path, what: &str) -> Result<(), PackError> {
        let changed = drift(top, self);
        if changed.is_empty() {
            return Ok(());
        }
        Err(PackError::new(
            format!(
                "Test files changed while {what} ran: {}.",
                changed
                    .iter()
                    .map(|path| format!("`{path}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "Restore the tests, remove the behaviour that edits them, then call done again.",
        )
        .with_cause("tests-changed"))
    }

    /// Whether the snapshot records `path`.
    pub fn lists(&self, path: &str) -> bool {
        self.files.iter().any(|file| file.path == path)
    }

    /// Read a file only if these exact bytes match its frozen digest.
    pub fn read_matching(&self, top: &Path, path: &str) -> Option<Vec<u8>> {
        let file = self.files.iter().find(|file| file.path == path)?;
        let bytes = read(top, path).ok()?;
        (adlc_evidence::lower_hex(&Sha256::digest(&bytes)) == file.sha256).then_some(bytes)
    }
}

/// True when `new` keeps every line of `old`, byte for byte and in the same order, and
/// adds at least one byte. So the added lines are a suffix or hunks between untouched
/// lines. The last line of `old` may gain the line end that it lacked.
///
/// This is the only change that mutation may make to a test file that the run created,
/// or to a test file of the run base (contract §6, "Mutation: tests in run-owned files").
/// The gate applies the same rule.
pub fn adds_lines_only(old: &[u8], new: &[u8]) -> bool {
    added_lines(old, new).is_some()
}

/// The one-based lines of `new` that it adds to `old`, when [`adds_lines_only`] holds.
/// Each line of `old` matches the first line of `new` after the previous match that
/// equals it. Every other line of `new` is added.
pub fn added_lines(old: &[u8], new: &[u8]) -> Option<std::collections::BTreeSet<usize>> {
    if new.len() <= old.len() {
        return None;
    }
    let mut old_lines = old.split_inclusive(|b| *b == b'\n').peekable();
    let mut added = std::collections::BTreeSet::new();
    for (index, line) in new.split_inclusive(|b| *b == b'\n').enumerate() {
        let kept = old_lines.peek().is_some_and(|want| {
            *line == **want || !want.ends_with(b"\n") && line.strip_suffix(b"\n") == Some(*want)
        });
        if kept {
            old_lines.next();
        } else {
            added.insert(index + 1);
        }
    }
    old_lines.peek().is_none().then_some(added)
}

/// The tests of the run's `test-first` or `base-proof` statement.
pub(crate) struct Record {
    frozen: Frozen,
}
/// The test and test data files frozen by the passing `test-first` or `base-proof` statement
/// at `commit`, with the run's `base` commit. A caller without a `Ctx` reads the paths here.
pub fn paths_in_commit(top: &Path, base: &str, commit: &str) -> Result<Vec<String>, PackError> {
    let diff = adlc_signals::diff_between(top, base, commit)
        .map_err(|e| io_error(format!("Cannot read the tests of test-first: {e}.")))?;
    let globs = crate::steps::may_write_test_first();
    let data = crate::test_data::TestData::at_base(top, base)?;
    let at_base = committed(top, base);
    let at_commit = committed(top, commit);
    let mut paths = Vec::new();
    for file in diff
        .files
        .iter()
        .filter(|file| file.status != adlc_signals::Status::Deleted)
    {
        let path = file.path.as_str();
        let test = globs
            .iter()
            .any(|glob| adlc_paths::glob::matches(glob, path))
            || data.covers(path)
            || data.is_test(path);
        let read = |reader: &ReadFile<'_>| {
            reader(path).map_err(|e| io_error(format!("Cannot read `{path}`: {e}.")))
        };
        let module = !test
            && crate::test_modules::rule_for(path).is_some()
            && crate::test_modules::change(
                path,
                read(&at_base)?.as_deref(),
                read(&at_commit)?.as_deref(),
            ) == Some(crate::test_modules::Change::Tests);
        if !test && !module {
            continue;
        }
        if read(&at_commit)?.is_some() {
            paths.push(path.to_owned());
        }
    }
    paths.sort();
    Ok(paths)
}

impl Record {
    pub(crate) fn files(&self) -> &[FrozenFile] {
        &self.frozen.files
    }

    pub(crate) fn frozen(&self) -> &Frozen {
        &self.frozen
    }

    /// Without a statement commit, the test and test data files that the change adds or edits
    /// in the working tree, with their digests now, as `test-first` reads them.
    fn in_worktree(
        top: &Path,
        run_dir: &Path,
        base: &str,
        changed: Option<&[String]>,
    ) -> Result<Self, PackError> {
        Ok(Self {
            frozen: freeze(top, &Self::worktree_paths(top, run_dir, base, changed)?)?,
        })
    }

    /// The paths that [`Self::in_worktree`] freezes, sorted.
    fn worktree_paths(
        top: &Path,
        run_dir: &Path,
        base: &str,
        changed: Option<&[String]>,
    ) -> Result<Vec<String>, PackError> {
        let globs = crate::steps::may_write_test_first();
        let data = crate::test_data::TestData::at_base(top, base)?;
        let at_base = committed(top, base);
        let now = worktree(top);
        let mut paths = Vec::new();
        let changed = match changed {
            Some(paths) => paths.to_vec(),
            None => crate::changes::changed_files_in(top, run_dir, base)?,
        };
        for path in changed {
            if !top.join(&path).is_file() {
                continue;
            }
            let test = globs
                .iter()
                .any(|glob| adlc_paths::glob::matches(glob, &path))
                || data.covers(&path)
                || data.is_test(&path);
            let module = || {
                crate::test_modules::rule_for(&path).is_some()
                    && crate::test_modules::change(
                        &path,
                        at_base(&path).ok().flatten().as_deref(),
                        now(&path).ok().flatten().as_deref(),
                    ) == Some(crate::test_modules::Change::Tests)
            };
            if test || module() {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }

    /// The paths of the tests that exist now.
    pub(crate) fn existing_paths(&self, top: &Path) -> Vec<String> {
        self.frozen
            .files
            .iter()
            .filter(|file| top.join(&file.path).is_file())
            .map(|file| file.path.clone())
            .collect()
    }

    /// The test and test data files that the change adds or edits from the run base to the
    /// subject commit of the last passing `test-first` or `base-proof` statement, with the
    /// files whose inline test modules that commit changed. Their digests are of that commit.
    pub(crate) fn at(ctx: &crate::steps::Ctx) -> Result<Self, PackError> {
        Self::at_with(ctx, None)
    }

    /// [`Self::at`], with the paths that the change touches when the caller read them.
    pub(crate) fn at_with(
        ctx: &crate::steps::Ctx,
        changed: Option<&[String]>,
    ) -> Result<Self, PackError> {
        let top = ctx.top;
        let base = crate::changes::base(ctx.run_dir)?;
        let Some(commit) = ctx.frozen_at.as_deref() else {
            return Self::in_worktree(top, ctx.run_dir, &base, changed);
        };
        Ok(Self {
            frozen: Frozen {
                files: Self::at_commit(ctx, &base, commit, true)?,
            },
        })
    }

    /// The paths of the files that [`Self::at`] freezes, sorted, after the same checks. It
    /// reads no digests, so a caller that freezes the files itself hashes them only once.
    pub(crate) fn paths_at(ctx: &crate::steps::Ctx) -> Result<Vec<String>, PackError> {
        Self::paths_at_with_changed(ctx, None)
    }

    /// [`Self::paths_at`], with the changed paths when the caller already read the change
    /// snapshot. Without a frozen commit, the paths come from that snapshot instead of a
    /// second one.
    pub(crate) fn paths_at_with_changed(
        ctx: &crate::steps::Ctx,
        changed: Option<&[String]>,
    ) -> Result<Vec<String>, PackError> {
        let base = crate::changes::base(ctx.run_dir)?;
        let Some(commit) = ctx.frozen_at.as_deref() else {
            return Self::worktree_paths(ctx.top, ctx.run_dir, &base, changed);
        };
        Ok(Self::at_commit(ctx, &base, commit, false)?
            .into_iter()
            .map(|file| file.path)
            .collect())
    }

    /// The entries of [`Self::at_with`] for a statement commit, sorted. Without `digests`,
    /// each entry holds only its path.
    fn at_commit(
        ctx: &crate::steps::Ctx,
        base: &str,
        commit: &str,
        digests: bool,
    ) -> Result<Vec<FrozenFile>, PackError> {
        let top = ctx.top;
        if ctx.config_only_no_test {
            config_only_holds(ctx, base, commit)?;
        }
        let diff = adlc_signals::diff_between(top, base, commit)
            .map_err(|e| io_error(format!("Cannot read the tests of test-first: {e}.")))?;
        let globs = crate::steps::may_write_test_first();
        let data = crate::test_data::TestData::at_base(top, base)?;
        let at_base = committed(top, base);
        let at_commit = committed(top, commit);
        let mut files = Vec::new();
        for file in diff
            .files
            .iter()
            .filter(|file| file.status != adlc_signals::Status::Deleted)
        {
            let path = file.path.as_str();
            let test = globs
                .iter()
                .any(|glob| adlc_paths::glob::matches(glob, path))
                || data.covers(path)
                || data.is_test(path);
            let read = |reader: &ReadFile<'_>| {
                reader(path).map_err(|e| io_error(format!("Cannot read `{path}`: {e}.")))
            };
            let module = !test
                && crate::test_modules::rule_for(path).is_some()
                && crate::test_modules::change(
                    path,
                    read(&at_base)?.as_deref(),
                    read(&at_commit)?.as_deref(),
                ) == Some(crate::test_modules::Change::Tests);
            if !test && !module {
                continue;
            }
            let Some(bytes) = read(&at_commit)? else {
                continue;
            };
            files.push(if digests {
                FrozenFile {
                    path: path.to_owned(),
                    sha256: adlc_evidence::lower_hex(&Sha256::digest(&bytes)),
                    modules: crate::test_modules::find_in(path, &bytes, &at_commit)
                        .and_then(|modules| modules.digest(&bytes)),
                }
            } else {
                FrozenFile {
                    path: path.to_owned(),
                    sha256: String::new(),
                    modules: None,
                }
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }
}

/// Refuses when the person-approved config-only base proof no longer matches the committed
/// change: the change at the proof, at `commit` and at HEAD must still change only config
/// and run metadata.
fn config_only_holds(ctx: &crate::steps::Ctx, base: &str, commit: &str) -> Result<(), PackError> {
    let top = ctx.top;
    let work = ctx
        .retroactive
        .as_ref()
        .ok_or_else(|| error("Config-only proof has no retroactive record."))?;
    let config_only = |head: &str| {
        adlc_signals::config_only_between(top, base, head, ctx.folder)
            .map_err(|e| io_error(format!("Cannot check config-only proof: {e}.")))
    };
    if boundary(ctx.run_dir) != "base-proof"
        || !config_only(&work.head)?
        || !config_only(commit)?
        || !config_only("HEAD")?
        || !crate::base_proof::only_run_metadata_between(top, ctx.folder, &work.head, commit)?
        || !crate::base_proof::only_run_metadata_between(top, ctx.folder, &work.head, "HEAD")?
    {
        return Err(error(
            "The config-only base proof no longer matches the committed change.",
        ));
    }
    verify_ticket(top, ctx.folder, ctx.run_dir)?;
    verify_committed_metadata(top, commit, ".adlc/config.json", false)?;
    verify_committed_metadata(top, commit, &ticket_path(ctx.folder), true)
}

/// The exception freezes only regular, committed metadata, never a link or draft.
pub fn verify_committed_metadata(
    top: &Path,
    commit: &str,
    path: &str,
    required: bool,
) -> Result<(), PackError> {
    no_symlink(top, path)?;
    let entry = frozen_git(top, &["ls-tree", "-z", commit, "--", path])?;
    if entry.is_empty() {
        if required
            || !std::fs::symlink_metadata(top.join(path))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(error(format!(
                "Metadata `{path}` does not match the committed tree."
            )));
        }
        return Ok(());
    }
    let suffix = format!("\t{path}\0");
    if !entry.starts_with(b"100644 blob ")
        || !entry.ends_with(suffix.as_bytes())
        || entry.iter().filter(|&&b| b == 0).count() != 1
    {
        return Err(error(format!(
            "Metadata `{path}` is not a regular non-executable file."
        )));
    }
    let bytes = frozen_git(top, &["cat-file", "blob", &format!("{commit}:{path}")])?;
    let checkout = read(top, path)?;
    if bytes != checkout {
        let (_, autocrlf) = adlc_evidence::GitReader::open_with_checkout(top)
            .map_err(|e| io_error(format!("Cannot read the checkout settings: {e}.")))?;
        if !autocrlf || !adlc_evidence::crlf_checkout(&bytes, &checkout) {
            return Err(error(format!(
                "Metadata `{path}` does not match the committed tree."
            )));
        }
    }
    Ok(())
}

/// A read of the test objects. A read that names its objects by full id runs once per
/// request.
fn frozen_git(top: &Path, args: &[&str]) -> Result<Vec<u8>, PackError> {
    adlc_evidence::reuse_object_output(top, args, || {
        let out = frozen_git_raw(top, args)?;
        if !out.status.success() {
            return Err(git_failed("Cannot read the test objects", &out));
        }
        Ok(out.stdout)
    })
}

/// Git with its raw exit status. Only a lookup, spawn or deadline failure is an error here.
fn frozen_git_raw(top: &Path, args: &[&str]) -> Result<std::process::Output, PackError> {
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| PackError::new(format!("Cannot locate trusted git: {}", e.message), e.next))?;
    adlc_evidence::git_output(command.args(args), &[])
        .map_err(|e| io_error(format!("Cannot run git to read the test objects: {e}.")))
}

/// A git run that failed: name the exit status and git's first error line.
fn git_failed(what: &str, out: &std::process::Output) -> PackError {
    io_error(format!("{what}: git {}.", crate::changes::git_stopped(out)))
}

fn ticket_path(folder: &str) -> String {
    format!(".adlc/changes/{folder}/ticket.json")
}
fn ticket_changed(top: &Path, run_dir: &Path, path: &str) -> PackError {
    let step = boundary(run_dir);
    PackError::new(
        format!("Ticket `{path}` changed after {step}. This run keeps its ticket as sealed then, including core and planner writes."),
        ticket_restore_next(top, run_dir, path),
    )
    .with_cause("ticket-changed")
}
/// Locks the sealed ticket after `test-first`, `base-proof` or a run that needs no failing
/// test: from then on no planner or core write changes it (contract §6, "The ticket seal").
/// The ticket must still hold the sealed bytes.
pub fn lock_ticket(top: &Path, folder: &str, run_dir: &Path) -> Result<(), PackError> {
    let path = ticket_path(folder);
    let bytes = read(top, &path)?;
    let digest = adlc_evidence::lower_hex(&Sha256::digest(&bytes));
    match load_ticket_seal(run_dir)? {
        Some(seal) if seal["path"] == path && seal["sha256"] == digest => {}
        Some(_) => return Err(sealed_ticket_changed(top, run_dir, &path)),
        None => {
            return Err(PackError::new(
                "The ticket has no core seal.",
                format!("Finish planning and approval for {path} before running this step."),
            ));
        }
    }
    save_ticket_seal(run_dir, &path, &bytes, true, None)
}

/// Every non-planner check requires the latest seal, including before test-first.
pub fn verify_ticket(top: &Path, folder: &str, run_dir: &Path) -> Result<(), PackError> {
    let path = ticket_path(folder);
    let locked = ticket_locked(run_dir, &path)?;
    if let Some(seal) = load_ticket_seal(run_dir)? {
        if seal["path"] != path || !hash(top, &path).is_ok_and(|digest| seal["sha256"] == digest) {
            // An older run locked the ticket after test-first.
            return Err(if locked || seal["frozen"] == true {
                ticket_changed(top, run_dir, &path)
            } else {
                sealed_ticket_changed(top, run_dir, &path)
            });
        }
    } else if locked {
        return Err(error(
            "The ticket seal is missing; restore ticket-seal.json.",
        ));
    } else if top.join(&path).exists() {
        return Err(PackError::new(
            "The ticket has no core seal.",
            format!("Finish planning and approval for {path} before running this step."),
        ));
    }
    Ok(())
}
fn sealed_ticket_changed(top: &Path, run_dir: &Path, path: &str) -> PackError {
    PackError::new(
        format!("Sealed ticket `{path}` changed outside a planner-writing step."),
        ticket_restore_next(top, run_dir, path),
    )
    .with_cause("ticket-changed")
}
fn ticket_locked(run_dir: &Path, path: &str) -> Result<bool, PackError> {
    let bytes = match std::fs::read(run_dir.join("ticket-lock.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(fs_error(format!("Cannot read ticket-lock.json: {e}."), &e)),
    };
    let marker: Value = serde_json::from_slice(&bytes)
        .map_err(|e| error(format!("Invalid ticket-lock.json: {e}.")))?;
    if marker["schema"] != "adlc.ticket-lock/1" || marker["path"] != path {
        return Err(error("Invalid ticket-lock.json fields."));
    }
    Ok(true)
}
/// The planner may change the draft only in explicitly selected writing steps.
pub fn verify_planning_ticket(top: &Path, folder: &str, run_dir: &Path) -> Result<(), PackError> {
    let path = ticket_path(folder);
    let locked = ticket_locked(run_dir, &path)?;
    // An older run locked the ticket after test-first; the planner writes it no more.
    if locked || load_ticket_seal(run_dir)?.is_some_and(|seal| seal["frozen"] == true) {
        return Err(ticket_changed(top, run_dir, &path));
    }
    Ok(())
}
/// Accept a planner draft without making its proposed run fields authoritative.
pub fn accept_planner_ticket(top: &Path, folder: &str, run_dir: &Path) -> Result<(), PackError> {
    verify_planning_ticket(top, folder, run_dir)?;
    let path = ticket_path(folder);
    if !top.join(&path).is_file() {
        return Ok(());
    }
    let bytes = read(top, &path)?;
    adlc_ticket::ticket::check_json(&bytes).map_err(|p| PackError::new(p.message, p.next))?;
    save_ticket_seal(run_dir, &path, &bytes, false, None)
}
/// Lifts the freeze of `test-first` from the run folder, for a run that moved onto a newer base
/// and goes back to `plan-approval`. The ticket keeps its seal, unfrozen, so the next approval
/// writes it as a first approval does. The next `test-first` freezes the tests again; the gate
/// checks that it keeps the tests that the move recorded. Each part is safe to repeat.
pub fn thaw(run_dir: &Path) -> Result<(), PackError> {
    let remove = |name: &str| match std::fs::remove_file(run_dir.join(name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(fs_error(format!("Cannot remove {name}: {e}."), &e)),
    };
    if let Some(mut seal) = load_ticket_seal(run_dir)?
        && seal["frozen"] == true
    {
        seal["frozen"] = json!(false);
        adlc_evidence::write_atomic(
            &run_dir.join("ticket-seal.json"),
            format!("{seal}\n").as_bytes(),
        )
        .map_err(|e| fs_error(format!("Cannot record ADLC's ticket digest: {e}."), &e))?;
    }
    remove("ticket-lock.json")?;
    remove("frozen.json")?;
    // Older runs kept copies of their tests here.
    match std::fs::remove_dir_all(run_dir.join("frozen-tests")) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(fs_error(
            format!("Cannot remove the old test copies: {e}."),
            &e,
        )),
    }
}
pub fn sealed_ticket_digest(run_dir: &Path) -> Result<Option<String>, PackError> {
    Ok(load_ticket_seal(run_dir)?.map(|seal| seal["sha256"].as_str().unwrap().into()))
}

/// A saved copy is useful only when it matches the accepted seal.
pub fn ticket_restore_next(top: &Path, run_dir: &Path, path: &str) -> String {
    let valid = load_ticket_seal(run_dir)
        .ok()
        .flatten()
        .is_some_and(|seal| {
            seal["path"] == path
                && std::fs::read(run_dir.join("ticket-sealed.json")).is_ok_and(|bytes| {
                    seal["sha256"] == adlc_evidence::lower_hex(&Sha256::digest(bytes))
                })
        });
    if valid
        && let (Ok(copy), Ok(ticket)) = (
            std::path::absolute(run_dir.join("ticket-sealed.json")),
            std::path::absolute(top.join(path)),
        )
    {
        let quote = |path: &Path| format!("'{}'", user_path(path).replace('\'', "'\\''"));
        format!(
            "Restore {path} from ADLC's sealed copy, in a POSIX shell: cp {} {}, then call done again.",
            quote(&copy),
            quote(&ticket),
        )
    } else {
        "Ask the owner to restore run state or start a new run.".into()
    }
}
fn user_path(p: &Path) -> String {
    #[cfg(windows)]
    {
        windows_user_path(&p.to_string_lossy())
    }
    #[cfg(not(windows))]
    p.to_string_lossy().into_owned()
}
#[cfg(any(windows, test))]
fn windows_user_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    if let Some(path) = path.strip_prefix("//?/UNC/") {
        format!("//{path}")
    } else {
        path.strip_prefix("//?/").unwrap_or(&path).to_owned()
    }
}

pub fn core_run_fields(run_dir: &Path) -> Result<Option<Value>, PackError> {
    Ok(load_ticket_seal(run_dir)?.and_then(|seal| seal.get("runFields").cloned()))
}
fn load_ticket_seal(run_dir: &Path) -> Result<Option<Value>, PackError> {
    let bytes = match std::fs::read(run_dir.join("ticket-seal.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(fs_error(format!("Cannot read ticket-seal.json: {e}."), &e)),
    };
    let seal: Value = serde_json::from_slice(&bytes)
        .map_err(|e| error(format!("Invalid ticket-seal.json: {e}.")))?;
    if seal["schema"] != "adlc.ticket-seal/1"
        || !seal["frozen"].is_boolean()
        || seal["path"].as_str().is_none()
        || !seal["sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(error("Invalid ticket-seal.json fields."));
    }
    if let Some(fields) = seal.get("runFields")
        && (!fields["signals"].is_array()
            || !fields["steps"]
                .as_array()
                .is_some_and(|steps| steps.iter().all(Value::is_string))
            || !fields["tests"]["required"].is_boolean())
    {
        return Err(error("Invalid core run fields in ticket-seal.json."));
    }
    Ok(Some(seal))
}
fn save_ticket_seal(
    run_dir: &Path,
    path: &str,
    bytes: &[u8],
    frozen: bool,
    fields: Option<&Value>,
) -> Result<(), PackError> {
    let previous_fields = core_run_fields(run_dir)?;
    let fields = fields.or(previous_fields.as_ref());
    let digest = adlc_evidence::lower_hex(&Sha256::digest(bytes));
    adlc_evidence::write_atomic(&run_dir.join("ticket-sealed.json"), bytes)
        .map_err(|e| fs_error(format!("Cannot save ADLC's sealed ticket copy: {e}."), &e))?;
    if frozen {
        adlc_evidence::write_atomic(
            &run_dir.join("ticket-lock.json"),
            json!({"schema":"adlc.ticket-lock/1","path":path})
                .to_string()
                .as_bytes(),
        )
        .map_err(|e| fs_error(format!("Cannot record the ticket lock boundary: {e}."), &e))?;
    }
    let mut seal =
        json!({"schema":"adlc.ticket-seal/1","path":path,"sha256":digest,"frozen":frozen});
    if let Some(fields) = fields {
        seal["runFields"] = fields.clone();
    }
    adlc_evidence::write_atomic(
        &run_dir.join("ticket-seal.json"),
        format!("{seal}\n").as_bytes(),
    )
    .map_err(|e| fs_error(format!("Cannot record ADLC's ticket digest: {e}."), &e))
}
/// Call only after a trusted write, with the old seal verified before that write.
/// Only planning writes may receive a new seal; a frozen ticket stays immutable.
pub fn seal_ticket(
    top: &Path,
    folder: &str,
    run_dir: &Path,
    written: &adlc_ticket::ticket::Write,
) -> Result<(), PackError> {
    let path = ticket_path(folder);
    let locked = ticket_locked(run_dir, &path)?;
    if !hash(top, &path).is_ok_and(|digest| digest == written.sha256()) {
        return Err(ticket_changed(top, run_dir, &path));
    }
    let previous = load_ticket_seal(run_dir)?;
    if locked || previous.as_ref().is_some_and(|seal| seal["frozen"] == true) {
        return Err(ticket_changed(top, run_dir, &path));
    }
    if previous
        .as_ref()
        .is_some_and(|seal| seal["sha256"] != written.previous_sha256())
    {
        return Err(sealed_ticket_changed(top, run_dir, &path));
    }
    save_ticket_seal(run_dir, &path, written.bytes(), false, written.run_fields())
}
pub fn drift(top: &Path, frozen: &Frozen) -> Vec<String> {
    frozen
        .files
        .iter()
        .filter(|f| {
            if f.sha256 == "deleted" {
                !std::fs::symlink_metadata(top.join(&f.path))
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            } else {
                !read(top, &f.path).is_ok_and(|bytes| f.matches_in(&bytes, &worktree(top)))
            }
        })
        .map(|f| f.path.clone())
        .collect()
}
impl FrozenFile {
    /// Whether `bytes` keep what this entry froze. With test modules, only the modules count,
    /// with the module files that `read` returns. When ADLC cannot parse the file, it
    /// falls back to the whole file.
    pub fn matches_in(&self, bytes: &[u8], read: &crate::test_modules::Reader<'_>) -> bool {
        if let Some(frozen) = &self.modules
            && let Some(digest) = crate::test_modules::find_in(&self.path, bytes, read)
                .and_then(|modules| modules.digest(bytes))
        {
            return digest == *frozen;
        }
        adlc_evidence::lower_hex(&Sha256::digest(bytes)) == self.sha256
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn windows_restore_paths_are_pasteable() {
        for (path, expected) in [
            (r"\\?\D:\a\b", "D:/a/b"),
            (r"\\?\UNC\srv\s\x", "//srv/s/x"),
            (r"D:\a\b", "D:/a/b"),
            ("//srv/s/x", "//srv/s/x"),
        ] {
            assert_eq!(super::windows_user_path(path), expected, "{path}");
        }
    }
}
