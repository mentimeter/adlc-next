//! Whole-file hashes, kept in the run directory, not the ticket. A file with inline test modules
//! also keeps the digest of those modules; only they are frozen (see [`crate::test_modules`]).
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
            format!("Cannot read frozen file `{path}`: {e}."),
            format!("Make `{path}` readable, then call done again."),
        )
    })
}
/// Reads the module files that a file with frozen test modules declares from the working tree.
/// A symlink counts as a file that cannot be read, as it does in Git objects.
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
/// modules. When the core cannot parse it, the whole file is frozen.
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
    /// Whether the freeze records `path`.
    pub fn lists(&self, path: &str) -> bool {
        self.files.iter().any(|file| file.path == path)
    }

    /// Read a file only if these exact bytes match its frozen digest.
    pub fn read_matching(&self, top: &Path, path: &str) -> Option<Vec<u8>> {
        let file = self.files.iter().find(|file| file.path == path)?;
        let bytes = read(top, path).ok()?;
        (adlc_evidence::lower_hex(&Sha256::digest(&bytes)) == file.sha256).then_some(bytes)
    }

    pub fn save(&self, top: &Path, run_dir: &Path) -> Result<(), PackError> {
        let mut ticket = None;
        for file in &self.files {
            if is_ticket(&file.path) {
                let bytes = read(top, &file.path)?;
                if adlc_evidence::lower_hex(&Sha256::digest(&bytes)) != file.sha256 {
                    return Err(ticket_changed(top, run_dir, &file.path));
                }
                if ticket_locked(run_dir, &file.path)? {
                    verify_seal_state(run_dir, file)?;
                } else {
                    if load_ticket_seal(run_dir)?
                        .is_some_and(|seal| seal["sha256"] != file.sha256 || seal["frozen"] == true)
                    {
                        return Err(sealed_ticket_changed(top, run_dir, &file.path));
                    }
                    ticket = Some((file, bytes));
                }
            }
        }
        self.save_copies(top, run_dir)?;
        let value = json!({"files":self.files.iter().map(|f| {
            let mut entry = json!({"path":f.path,"sha256":f.sha256});
            if let Some(modules) = &f.modules {
                entry["testModules"] = json!(modules);
            }
            entry
        }).collect::<Vec<_>>()});
        adlc_evidence::write_atomic(
            &run_dir.join("frozen.json"),
            format!("{value}\n").as_bytes(),
        )
        .map_err(|e| fs_error(format!("Cannot save frozen.json: {e}."), &e))?;
        if let Some((file, bytes)) = ticket {
            save_ticket_seal(run_dir, &file.path, &bytes, true, None)?;
        }
        self.prune_copies(run_dir)
    }

    /// Keep a copy of each frozen test's bytes under its digest. A later step compares a
    /// grown test with these exact bytes (see [`adds_lines_only`]).
    fn save_copies(&self, top: &Path, run_dir: &Path) -> Result<(), PackError> {
        let dir = run_dir.join(COPIES);
        for file in self.files.iter().filter(|file| has_copy(file)) {
            let target = dir.join(&file.sha256);
            if copy(run_dir, &file.sha256).is_some() {
                continue;
            }
            let bytes = read(top, &file.path)?;
            // A file that changed since the freeze gets no copy. Growth then fails closed.
            if adlc_evidence::lower_hex(&Sha256::digest(&bytes)) != file.sha256 {
                continue;
            }
            std::fs::create_dir_all(&dir)
                .and_then(|()| adlc_evidence::write_atomic(&target, &bytes))
                .map_err(|e| {
                    fs_error(
                        format!("Cannot save a copy of frozen test `{}`: {e}.", file.path),
                        &e,
                    )
                })?;
        }
        Ok(())
    }

    /// Remove the copies that no frozen file names any more.
    fn prune_copies(&self, run_dir: &Path) -> Result<(), PackError> {
        let Ok(entries) = std::fs::read_dir(run_dir.join(COPIES)) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let kept = self
                .files
                .iter()
                .any(|file| has_copy(file) && name.to_str() == Some(file.sha256.as_str()));
            if !kept {
                std::fs::remove_file(entry.path()).map_err(|e| {
                    fs_error(format!("Cannot remove an old frozen test copy: {e}."), &e)
                })?;
            }
        }
        Ok(())
    }
    pub fn load(run_dir: &Path) -> Result<Option<Self>, PackError> {
        let text = match std::fs::read_to_string(run_dir.join("frozen.json")) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(fs_error(format!("Cannot read frozen.json: {e}."), &e)),
        };
        Self::parse(&text).map(Some)
    }
    fn parse(text: &str) -> Result<Self, PackError> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| error(format!("Invalid frozen.json: {e}.")))?;
        let entries = value["files"]
            .as_array()
            .ok_or_else(|| error("frozen.json needs a files array."))?;
        let mut files = Vec::new();
        for entry in entries {
            let path = entry["path"]
                .as_str()
                .filter(|p| {
                    !p.is_empty()
                        && !p.starts_with('/')
                        && !p.contains(['\\', ':'])
                        && !p.split('/').any(|s| ["", ".", ".."].contains(&s))
                })
                .ok_or_else(|| error("frozen.json has an invalid relative path."))?;
            let sha256 = entry["sha256"]
                .as_str()
                .filter(|s| {
                    *s == "deleted" || s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .ok_or_else(|| error("frozen.json has an invalid sha256."))?;
            let modules = match entry.get("testModules") {
                None => None,
                Some(digest) => Some(
                    digest
                        .as_str()
                        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                        .ok_or_else(|| error("frozen.json has an invalid testModules digest."))?
                        .to_owned(),
                ),
            };
            if modules.is_some() && sha256 == "deleted" {
                return Err(error("frozen.json has test modules for a deleted file."));
            }
            files.push(FrozenFile {
                path: path.into(),
                sha256: sha256.into(),
                modules,
            });
        }
        Ok(Self { files })
    }
}

/// The run-folder directory that keeps copies of frozen test bytes, named by digest.
const COPIES: &str = "frozen-tests";

fn has_copy(file: &FrozenFile) -> bool {
    file.sha256 != "deleted" && !file.path.starts_with(".adlc/")
}

/// The frozen bytes with this digest, when the run kept a copy and the copy still matches.
pub(crate) fn copy(run_dir: &Path, sha256: &str) -> Option<Vec<u8>> {
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = std::fs::read(run_dir.join(COPIES).join(sha256)).ok()?;
    (adlc_evidence::lower_hex(&Sha256::digest(&bytes)) == sha256).then_some(bytes)
}

/// True when `new` keeps every line of `old`, byte for byte and in the same order, and
/// adds at least one byte. So the added lines are a suffix or hunks between untouched
/// lines. The last line of `old` may gain the line end that it lacked.
///
/// This is the only change that mutation may make to a test file that the run created
/// (contract §6, "Mutation: tests in run-owned files"). The gate applies the same rule.
pub fn adds_lines_only(old: &[u8], new: &[u8]) -> bool {
    if new.len() <= old.len() {
        return false;
    }
    let mut old_lines = old.split_inclusive(|b| *b == b'\n');
    let Some(mut want) = old_lines.next() else {
        return true;
    };
    for line in new.split_inclusive(|b| *b == b'\n') {
        let open_end = !want.ends_with(b"\n");
        if line == want || open_end && line.strip_suffix(b"\n") == Some(want) {
            match old_lines.next() {
                Some(next) => want = next,
                None => return true,
            }
        }
    }
    false
}

/// Keep both the hashes and the exact accepted record across command execution.
pub(crate) struct Record {
    frozen: Frozen,
    bytes: Vec<u8>,
}
impl Record {
    pub(crate) fn files(&self) -> &[FrozenFile] {
        &self.frozen.files
    }
    pub(crate) fn load(run_dir: &Path) -> Result<Self, PackError> {
        let bytes = std::fs::read(run_dir.join("frozen.json"))
            .map_err(|e| error(format!("Cannot read required frozen.json: {e}.")))?;
        let text =
            std::str::from_utf8(&bytes).map_err(|e| error(format!("Invalid frozen.json: {e}.")))?;
        let frozen = Frozen::parse(text)?;
        Ok(Self { frozen, bytes })
    }

    pub(crate) fn frozen(&self) -> &Frozen {
        &self.frozen
    }

    /// Accept new bytes for one frozen test for the rest of this call. The caller has
    /// checked that the test only grew. `frozen.json` keeps its bytes until the freeze.
    pub(crate) fn accept_growth(&mut self, path: &str, sha256: String) {
        if let Some(file) = self.frozen.files.iter_mut().find(|file| file.path == path) {
            file.sha256 = sha256;
        }
    }

    pub(crate) fn verify(&self, top: &Path, run_dir: &Path) -> Result<(), PackError> {
        for file in self
            .frozen
            .files
            .iter()
            .filter(|file| is_ticket(&file.path))
        {
            verify_ticket_file(top, run_dir, file)?;
        }
        let mut changed = drift(top, &self.frozen);
        if boundary(run_dir) == "base-proof" {
            changed.extend(
                self.frozen
                    .files
                    .iter()
                    .filter(|file| no_symlink(top, &file.path).is_err())
                    .map(|file| file.path.clone()),
            );
            changed.sort();
            changed.dedup();
        }
        if !changed.is_empty() {
            let step = boundary(run_dir);
            let mut next = "Restore the frozen files (see git diff) and change the code instead, then call done.".to_owned();
            if step == "test-first" {
                next.push_str(" If a frozen test itself is wrong, ask the owner at build to allow a fix with the `confirm` action, kind `refreeze-tests`.");
            }
            return Err(PackError::new(
                format!(
                    "Frozen test or config {} changed after {step}.{}",
                    changed
                        .iter()
                        .map(|p| format!("`{p}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    unparsed_note(top, &self.frozen, &changed),
                ),
                next,
            )
            .with_cause("frozen-changed"));
        }
        if std::fs::read(run_dir.join("frozen.json")).ok().as_ref() != Some(&self.bytes) {
            return Err(
                error("frozen.json changed while commands ran.").with_cause("frozen-changed")
            );
        }
        Ok(())
    }

    /// Build checks anchor the cache to immutable test-first/base-proof objects. Mutation
    /// retains its existing in-call record checks without Git reads before baseline.
    pub(crate) fn verify_at(&self, ctx: &crate::steps::Ctx) -> Result<(), PackError> {
        let (top, run_dir) = (ctx.top, ctx.run_dir);
        self.verify(top, run_dir)?;
        let step = boundary(run_dir);
        let base_proof = step == "base-proof";
        if let Some(commit) = ctx.frozen_at.as_deref() {
            let base = ctx.frozen_base.as_deref().ok_or_else(|| {
                error("The frozen test base is missing from the checked run state.")
            })?;
            if crate::changes::base(run_dir)? != base {
                return Err(error("The run base differs from the checked run start."));
            }
            if base == commit {
                return Err(error(format!("The frozen test base must precede {step}.")));
            }
            // Runs started before the first commit use a tree, not an ancestor commit.
            if base != crate::changes::empty_tree(top)? {
                ancestor(top, base, commit, step)?;
            }
            let diff = adlc_signals::diff_between(top, base, commit)
                .map_err(|e| io_error(format!("Cannot read frozen test objects: {e}.")))?;
            if ctx.config_only_no_test {
                let work = ctx
                    .existing_work
                    .as_ref()
                    .ok_or_else(|| error("Config-only proof has no existing-work record."))?;
                let config_only = |head: &str| {
                    adlc_signals::config_only_between(top, base, head, ctx.run)
                        .map_err(|e| io_error(format!("Cannot check config-only proof: {e}.")))
                };
                if !base_proof
                    || !config_only(&work.head)?
                    || !config_only(commit)?
                    || !config_only("HEAD")?
                    || !crate::base_proof::only_run_metadata_between(
                        top, ctx.run, &work.head, commit,
                    )?
                    || !crate::base_proof::only_run_metadata_between(
                        top, ctx.run, &work.head, "HEAD",
                    )?
                {
                    return Err(error(
                        "The config-only base proof no longer matches the committed change.",
                    ));
                }
                verify_ticket(top, ctx.run, run_dir)?;
                verify_committed_metadata(top, commit, ".adlc/config.json", false)?;
                verify_committed_metadata(top, commit, &ticket_path(ctx.run), true)?;
            }
            let globs = crate::steps::may_write_test_first();
            // Test data of the base config freezes with the tests (contract §6).
            let data = crate::test_data::TestData::at_base(top, base)?;
            let frozen_test = |path: &str| {
                globs
                    .iter()
                    .any(|glob| adlc_paths::glob::matches(glob, path))
                    || data.covers(path)
            };
            let mut paths: Vec<_> = diff
                .files
                .iter()
                .filter(|file| {
                    (base_proof || file.status != adlc_signals::Status::Deleted)
                        && frozen_test(&file.path)
                })
                .map(|file| file.path.clone())
                .collect();
            // A file with frozen test modules counts as a test that test-first changed.
            paths.extend(
                diff.files
                    .iter()
                    .filter(|file| {
                        file.status != adlc_signals::Status::Deleted
                            && self
                                .frozen
                                .files
                                .iter()
                                .any(|f| f.path == file.path && f.modules.is_some())
                    })
                    .map(|file| file.path.clone()),
            );
            if base_proof {
                paths.extend(diff.files.iter().filter_map(|file| {
                    if let adlc_signals::Status::Renamed { from } = &file.status
                        && frozen_test(from)
                    {
                        return Some(from.clone());
                    }
                    None
                }));
                paths.sort();
                paths.dedup();
            }
            let ticket = sealed_ticket(run_dir);
            let required = !base_proof
                || (!ctx.config_only_no_test
                    && (ctx.tests_required
                        || ticket
                            .as_ref()
                            .is_none_or(|ticket| ticket["tests"]["required"] != false)));
            if !required {
                paths.clear();
            }
            if paths.is_empty() && required {
                return Err(error(format!(
                    "No changed frozen test at {step}; write the failing test and restart the run."
                )));
            }
            let config = frozen_git(
                top,
                &["ls-tree", "--name-only", commit, "--", ".adlc/config.json"],
            )?;
            if !config.is_empty() {
                paths.push(".adlc/config.json".into());
            } else if top.join(".adlc/config.json").exists() {
                return Err(error(format!(
                    "Frozen test or config `.adlc/config.json` was added after {step}."
                )));
            }
            for path in paths {
                let cached = self
                    .frozen
                    .files
                    .iter()
                    .find(|file| file.path == path)
                    .ok_or_else(|| {
                        error(format!(
                            "Frozen file `{path}` is missing from frozen.json; {step} recorded it."
                        ))
                    })?;
                if base_proof
                    && frozen_git(top, &["ls-tree", "--name-only", commit, "--", &path])?.is_empty()
                {
                    if cached.sha256 != "deleted" {
                        return Err(error(format!(
                            "Deleted frozen test `{path}` differs from the {step} statement."
                        )));
                    }
                    continue;
                }
                let bytes = frozen_git(top, &["cat-file", "blob", &format!("{commit}:{path}")])?;
                // Mutation may add tests to a test that the run created at test-first.
                let grown = || {
                    !base_proof
                        && !path.starts_with(".adlc/")
                        && diff.files.iter().any(|file| {
                            file.path == path && file.status == adlc_signals::Status::Added
                        })
                        && copy(run_dir, &cached.sha256)
                            .or_else(|| {
                                // Mutation checks a grown test before its freeze keeps a copy.
                                read(top, &path).ok().filter(|current| {
                                    adlc_evidence::lower_hex(&Sha256::digest(current))
                                        == cached.sha256
                                })
                            })
                            .is_some_and(|grown| adds_lines_only(&bytes, &grown))
                };
                if !cached.matches_in(&bytes, &committed(top, commit)) && !grown() {
                    // Statement blobs use Git's canonical bytes. Keep the same
                    // personal CRLF checkout exception as clean statements.
                    let (_, autocrlf) =
                        adlc_evidence::GitReader::open_with_checkout(top).map_err(|e| {
                            io_error(format!("Cannot read frozen checkout settings: {e}."))
                        })?;
                    if !autocrlf || !adlc_evidence::crlf_checkout(&bytes, &read(top, &path)?) {
                        return Err(error(format!(
                            "Frozen file `{path}` in frozen.json differs from the {step} statement."
                        )));
                    }
                }
            }
        }
        self.verify(top, run_dir)
    }
}

/// Refuse when `base` is not an ancestor of `commit`. Git exits 1 for "not an ancestor", which
/// is changed state; any other exit is a git error that a retry may clear.
fn ancestor(top: &Path, base: &str, commit: &str, step: &str) -> Result<(), PackError> {
    let out = frozen_git_raw(top, &["merge-base", "--is-ancestor", base, commit])?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(error(format!(
            "The frozen test base is not an ancestor of {step}."
        ))),
        _ => Err(git_failed(
            "Cannot check that the frozen test base precedes the statement",
            &out,
        )),
    }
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
            .map_err(|e| io_error(format!("Cannot read frozen checkout settings: {e}.")))?;
        if !autocrlf || !adlc_evidence::crlf_checkout(&bytes, &checkout) {
            return Err(error(format!(
                "Metadata `{path}` does not match the committed tree."
            )));
        }
    }
    Ok(())
}

fn frozen_git(top: &Path, args: &[&str]) -> Result<Vec<u8>, PackError> {
    let out = frozen_git_raw(top, args)?;
    if !out.status.success() {
        return Err(git_failed("Cannot read frozen test objects", &out));
    }
    Ok(out.stdout)
}

/// Git with its raw exit status. Only a lookup, spawn or deadline failure is an error here.
fn frozen_git_raw(top: &Path, args: &[&str]) -> Result<std::process::Output, PackError> {
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| PackError::new(format!("Cannot locate trusted git: {}", e.message), e.next))?;
    adlc_evidence::git_output(command.args(args), &[])
        .map_err(|e| io_error(format!("Cannot run git to read frozen test objects: {e}.")))
}

/// A git run that failed: name the exit status and git's first error line.
fn git_failed(what: &str, out: &std::process::Output) -> PackError {
    io_error(format!("{what}: git {}.", crate::changes::git_stopped(out)))
}

fn ticket_path(run: &str) -> String {
    format!(".adlc/changes/{run}/ticket.json")
}
fn is_ticket(path: &str) -> bool {
    path.starts_with(".adlc/changes/")
        && path.ends_with("/ticket.json")
        && path.split('/').count() == 4
}
fn ticket_changed(top: &Path, run_dir: &Path, path: &str) -> PackError {
    let step = boundary(run_dir);
    PackError::new(
        format!("Frozen ticket `{path}` changed after {step}."),
        format!(
            "{}; the whole ticket is frozen after {step}, including core and planner writes.",
            ticket_restore_next(top, run_dir, path).trim_end_matches('.')
        ),
    )
    .with_cause("frozen-changed")
}
/// Every non-planner check requires the latest seal, including before test-first.
pub fn verify_ticket(top: &Path, run: &str, run_dir: &Path) -> Result<(), PackError> {
    let path = ticket_path(run);
    let locked = ticket_locked(run_dir, &path)?;
    if let Some(file) = Frozen::load(run_dir)?
        .into_iter()
        .flat_map(|f| f.files)
        .find(|file| file.path == path)
    {
        verify_ticket_file(top, run_dir, &file)?;
    } else if let Some(seal) = load_ticket_seal(run_dir)? {
        if locked || seal["frozen"] == true {
            return Err(error(
                "The frozen ticket entry is missing from frozen.json.",
            ));
        }
        if seal["path"] != path || !hash(top, &path).is_ok_and(|digest| seal["sha256"] == digest) {
            return Err(sealed_ticket_changed(top, run_dir, &path));
        }
    } else if locked {
        return Err(error(
            "Frozen ticket seal state is missing; restore frozen.json and ticket-seal.json.",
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
    .with_cause("frozen-changed")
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
pub fn verify_planning_ticket(top: &Path, run: &str, run_dir: &Path) -> Result<(), PackError> {
    let path = ticket_path(run);
    let locked = ticket_locked(run_dir, &path)?;
    if let Some(file) = Frozen::load(run_dir)?
        .into_iter()
        .flat_map(|f| f.files)
        .find(|f| f.path == path)
    {
        verify_ticket_file(top, run_dir, &file)?;
        return Err(ticket_changed(top, run_dir, &path));
    } else if locked || load_ticket_seal(run_dir)?.is_some_and(|seal| seal["frozen"] == true) {
        return Err(error("Frozen ticket seal state is missing."));
    }
    Ok(())
}
/// Accept a planner draft without making its proposed run fields authoritative.
pub fn accept_planner_ticket(top: &Path, run: &str, run_dir: &Path) -> Result<(), PackError> {
    verify_planning_ticket(top, run, run_dir)?;
    let path = ticket_path(run);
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
        .map_err(|e| fs_error(format!("Cannot record the core's ticket digest: {e}."), &e))?;
    }
    remove("ticket-lock.json")?;
    remove("frozen.json")?;
    match std::fs::remove_dir_all(run_dir.join(COPIES)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(fs_error(
            format!("Cannot remove the frozen test copies: {e}."),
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
            "Restore {path} from the core's sealed copy, in a POSIX shell: cp {} {}, then call done again.",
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
fn verify_ticket_file(top: &Path, run_dir: &Path, file: &FrozenFile) -> Result<(), PackError> {
    verify_seal_state(run_dir, file)?;
    if !hash(top, &file.path).is_ok_and(|digest| digest == file.sha256) {
        return Err(ticket_changed(top, run_dir, &file.path));
    }
    Ok(())
}
fn verify_seal_state(run_dir: &Path, file: &FrozenFile) -> Result<(), PackError> {
    let seal = load_ticket_seal(run_dir)?
        .ok_or_else(|| error("ticket-seal.json is missing for a frozen ticket."))?;
    if seal["frozen"] != true || seal["path"] != file.path || seal["sha256"] != file.sha256 {
        return Err(error(
            "ticket-seal.json does not match the accepted frozen ticket.",
        ));
    }
    Ok(())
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
    adlc_evidence::write_atomic(&run_dir.join("ticket-sealed.json"), bytes).map_err(|e| {
        fs_error(
            format!("Cannot save the core's sealed ticket copy: {e}."),
            &e,
        )
    })?;
    if frozen {
        adlc_evidence::write_atomic(
            &run_dir.join("ticket-lock.json"),
            json!({"schema":"adlc.ticket-lock/1","path":path})
                .to_string()
                .as_bytes(),
        )
        .map_err(|e| fs_error(format!("Cannot record ticket freeze boundary: {e}."), &e))?;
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
    .map_err(|e| fs_error(format!("Cannot record the core's ticket digest: {e}."), &e))
}
/// Call only after a trusted write, with the old seal verified before that write.
/// Only planning writes may receive a new seal; a frozen ticket stays immutable.
pub fn seal_ticket(
    top: &Path,
    run: &str,
    run_dir: &Path,
    written: &adlc_ticket::ticket::Write,
) -> Result<(), PackError> {
    let path = ticket_path(run);
    let locked = ticket_locked(run_dir, &path)?;
    if !hash(top, &path).is_ok_and(|digest| digest == written.sha256()) {
        return Err(ticket_changed(top, run_dir, &path));
    }
    if Frozen::load(run_dir)?
        .is_some_and(|frozen| frozen.files.iter().any(|file| file.path == path))
    {
        return Err(ticket_changed(top, run_dir, &path));
    }
    let previous = load_ticket_seal(run_dir)?;
    if locked || previous.as_ref().is_some_and(|seal| seal["frozen"] == true) {
        return Err(error(
            "The frozen ticket entry is missing from frozen.json.",
        ));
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
    /// with the module files that `read` returns. When the core cannot parse the file, it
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
/// What the reader must know about a changed file with frozen test modules: that the core
/// checked it as a whole file, or what its digest covers besides the module texts.
fn unparsed_note(top: &Path, frozen: &Frozen, changed: &[String]) -> String {
    let mut notes = String::new();
    for file in frozen
        .files
        .iter()
        .filter(|file| file.modules.is_some() && changed.contains(&file.path))
    {
        let Ok(bytes) = read(top, &file.path) else {
            continue;
        };
        match crate::test_modules::find_in(&file.path, &bytes, &worktree(top)) {
            Some(crate::test_modules::Modules::Unparsed(reason)) => notes.push_str(&format!(
                " The core cannot parse `{}` ({reason}), so it cannot find the test module and treats the whole file as frozen.",
                file.path
            )),
            Some(modules) => {
                let outside = modules.outside_note();
                if !outside.is_empty() {
                    notes.push_str(&format!(
                        " The frozen test modules of `{}` include the items around each module, each definition or import of an assertion name and each macro import outside them, and what their module files bring in.{outside} Undo each of these that is new since the freeze.",
                        file.path
                    ));
                }
            }
            None => {}
        }
    }
    notes
}
pub fn frozen_paths(run_dir: &Path) -> Result<Vec<String>, PackError> {
    Ok(Frozen::load(run_dir)?
        .into_iter()
        .flat_map(|f| f.files)
        .map(|f| f.path)
        .collect())
}
/// The frozen paths that no edit may touch. A file with frozen test modules is left out: an
/// edit outside the modules stays allowed, and the core checks the modules at each step.
pub fn whole_frozen_paths(run_dir: &Path) -> Result<Vec<String>, PackError> {
    Ok(Frozen::load(run_dir)?
        .into_iter()
        .flat_map(|f| f.files)
        .filter(|f| f.modules.is_none())
        .map(|f| f.path)
        .collect())
}

#[cfg(test)]
mod tests {
    use adlc_conformance::test_env::git_in as git;
    use std::path::Path;

    fn commit(top: &Path, message: &str) -> String {
        let id = [
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ];
        git(
            top,
            &[
                &id[..],
                &["commit", "--quiet", "--allow-empty", "-m", message],
            ]
            .concat(),
        )
        .unwrap();
        git(top, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
    }

    /// Exit 1 of the ancestor check is changed state; another exit is a git error to retry.
    #[test]
    fn the_ancestor_check_tells_exit_one_from_other_exits() {
        let top = adlc_conformance::fixture::Scratch::temp("pack-freeze-ancestor");
        git(&top, &["init", "--quiet", "--initial-branch=master"]).unwrap();
        let first = commit(&top, "first");
        let second = commit(&top, "second");
        super::ancestor(&top, &first, &second, "test-first").unwrap();

        let error = super::ancestor(&top, &second, &first, "test-first").unwrap_err();
        assert!(error.message.contains("not an ancestor"), "{error:?}");
        assert!(error.next.contains("restart the run"), "{error:?}");

        let missing = "0".repeat(first.len());
        let error = super::ancestor(&top, &missing, &second, "test-first").unwrap_err();
        assert!(!error.message.contains("not an ancestor"), "{error:?}");
        assert!(
            error.message.contains("git stopped with exit "),
            "{error:?}"
        );
        assert!(!error.message.contains("exit 1:"), "{error:?}");
        assert!(error.next.contains("call done again"), "{error:?}");
    }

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
