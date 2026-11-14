//! Whole-file hashes, kept in the run directory, not the ticket.
use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenFile {
    pub path: String,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frozen {
    pub files: Vec<FrozenFile>,
}
fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.",
    )
}
fn hash(top: &Path, path: &str) -> Result<String, PackError> {
    Ok(format!("{:x}", Sha256::digest(read(top, path)?)))
}
fn read(top: &Path, path: &str) -> Result<Vec<u8>, PackError> {
    std::fs::read(top.join(path)).map_err(|e| {
        PackError::new(
            format!("Cannot read frozen file `{path}`: {e}."),
            format!("Make `{path}` readable, then call done again."),
        )
    })
}
pub fn freeze(top: &Path, paths: &[String]) -> Result<Frozen, PackError> {
    Ok(Frozen {
        files: paths
            .iter()
            .map(|path| {
                Ok(FrozenFile {
                    path: path.clone(),
                    sha256: hash(top, path)?,
                })
            })
            .collect::<Result<_, PackError>>()?,
    })
}
impl Frozen {
    pub fn save(&self, top: &Path, run_dir: &Path) -> Result<(), PackError> {
        let mut ticket = None;
        for file in &self.files {
            if is_ticket(&file.path) {
                let bytes = read(top, &file.path)?;
                if format!("{:x}", Sha256::digest(&bytes)) != file.sha256 {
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
        let value = json!({"files":self.files.iter().map(|f| json!({"path":f.path,"sha256":f.sha256})).collect::<Vec<_>>()});
        let temp = run_dir.join("frozen.json.tmp");
        std::fs::write(&temp, format!("{value}\n"))
            .and_then(|()| std::fs::rename(temp, run_dir.join("frozen.json")))
            .map_err(|e| error(format!("Cannot save frozen.json: {e}.")))?;
        if let Some((file, bytes)) = ticket {
            save_ticket_seal(run_dir, &file.path, &bytes, true, None)?;
        }
        Ok(())
    }
    pub fn load(run_dir: &Path) -> Result<Option<Self>, PackError> {
        let text = match std::fs::read_to_string(run_dir.join("frozen.json")) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error(format!("Cannot read frozen.json: {e}."))),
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
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(|| error("frozen.json has an invalid sha256."))?;
            files.push(FrozenFile {
                path: path.into(),
                sha256: sha256.into(),
            });
        }
        Ok(Self { files })
    }
}

/// Keep both the hashes and the exact accepted record across command execution.
pub(crate) struct Record {
    frozen: Frozen,
    bytes: Vec<u8>,
}
impl Record {
    pub(crate) fn load(run_dir: &Path) -> Result<Self, PackError> {
        let bytes = std::fs::read(run_dir.join("frozen.json"))
            .map_err(|e| error(format!("Cannot read required frozen.json: {e}.")))?;
        let text =
            std::str::from_utf8(&bytes).map_err(|e| error(format!("Invalid frozen.json: {e}.")))?;
        let frozen = Frozen::parse(text)?;
        Ok(Self { frozen, bytes })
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
        let changed = drift(top, &self.frozen);
        if !changed.is_empty() {
            return Err(PackError::new(
                format!(
                    "Frozen test or config {} changed after test-first.",
                    changed
                        .iter()
                        .map(|p| format!("`{p}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                "Restore the frozen files (see git diff) and change the code instead, then call done.",
            ));
        }
        if std::fs::read(run_dir.join("frozen.json")).ok().as_ref() != Some(&self.bytes) {
            return Err(error("frozen.json changed while commands ran."));
        }
        Ok(())
    }

    /// Build checks anchor the cache to immutable test-first objects. Mutation
    /// retains its existing in-call record checks without Git reads before baseline.
    pub(crate) fn verify_at(&self, ctx: &crate::steps::Ctx) -> Result<(), PackError> {
        let (top, run_dir) = (ctx.top, ctx.run_dir);
        if let Some(commit) = ctx.frozen_at.as_deref() {
            let base = ctx.frozen_base.as_deref().ok_or_else(|| {
                error("The frozen test base is missing from the checked run state.")
            })?;
            if crate::changes::base(run_dir)? != base {
                return Err(error("The run base differs from the checked run start."));
            }
            if base == commit {
                return Err(error("The frozen test base must precede test-first."));
            }
            // Runs started before the first commit use a tree, not an ancestor commit.
            if base != crate::changes::empty_tree(top)? {
                frozen_git(top, &["merge-base", "--is-ancestor", base, commit])
                    .map_err(|_| error("The frozen test base is not an ancestor of test-first."))?;
            }
            let diff = adlc_signals::diff_between(top, base, commit)
                .map_err(|e| error(format!("Cannot read frozen test objects: {e}.")))?;
            let globs = crate::steps::may_write_test_first();
            let mut paths: Vec<_> = diff
                .files
                .iter()
                .filter(|file| {
                    file.status != adlc_signals::Status::Deleted
                        && globs
                            .iter()
                            .any(|glob| adlc_paths::glob::matches(glob, &file.path))
                })
                .map(|file| file.path.clone())
                .collect();
            if paths.is_empty() {
                return Err(error(
                    "No changed frozen test at test-first; write the failing test and restart the run.",
                ));
            }
            let config = frozen_git(
                top,
                &["ls-tree", "--name-only", commit, "--", ".adlc/config.json"],
            )?;
            if !config.is_empty() {
                paths.push(".adlc/config.json".into());
            } else if top.join(".adlc/config.json").exists() {
                return Err(error(
                    "Frozen test or config `.adlc/config.json` was added after test-first.",
                ));
            }
            for path in paths {
                let cached = self.frozen.files.iter().find(|file| file.path == path)
                    .ok_or_else(|| error(format!("Frozen file `{path}` is missing from frozen.json; test-first recorded it.")))?;
                let bytes = frozen_git(top, &["cat-file", "blob", &format!("{commit}:{path}")])?;
                if format!("{:x}", Sha256::digest(&bytes)) != cached.sha256 {
                    // Statement blobs use Git's canonical bytes. Keep the same
                    // personal CRLF checkout exception as clean statements.
                    let (_, autocrlf) =
                        adlc_evidence::GitReader::open_with_checkout(top).map_err(|e| {
                            error(format!("Cannot read frozen checkout settings: {e}."))
                        })?;
                    if !autocrlf || !adlc_evidence::crlf_checkout(&bytes, &read(top, &path)?) {
                        return Err(error(format!(
                            "Frozen file `{path}` in frozen.json differs from the test-first statement."
                        )));
                    }
                }
            }
        }
        self.verify(top, run_dir)
    }
}

fn frozen_git(top: &Path, args: &[&str]) -> Result<Vec<u8>, PackError> {
    let out = adlc_evidence::git_read_command(top)
        .map_err(|e| error(format!("Cannot locate trusted git: {e}.")))?
        .args(args)
        .output()
        .map_err(|e| error(format!("Cannot read frozen test objects: {e}.")))?;
    if !out.status.success() {
        return Err(error(format!(
            "Cannot read frozen test objects: {}.",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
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
    PackError::new(
        format!("Frozen ticket `{path}` changed after test-first."),
        format!(
            "{}; the whole ticket is frozen after test-first, including core and planner writes.",
            ticket_restore_next(top, run_dir, path).trim_end_matches('.')
        ),
    )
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
}
fn ticket_locked(run_dir: &Path, path: &str) -> Result<bool, PackError> {
    let bytes = match std::fs::read(run_dir.join("ticket-lock.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(error(format!("Cannot read ticket-lock.json: {e}."))),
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
    save_ticket_seal(run_dir, &path, &bytes, false, None)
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
                && std::fs::read(run_dir.join("ticket-sealed.json"))
                    .is_ok_and(|bytes| seal["sha256"] == format!("{:x}", Sha256::digest(bytes)))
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
        Err(e) => return Err(error(format!("Cannot read ticket-seal.json: {e}."))),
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
    let digest = format!("{:x}", Sha256::digest(bytes));
    let copy = run_dir.join("ticket-sealed.json.tmp");
    std::fs::write(&copy, bytes)
        .and_then(|()| std::fs::rename(copy, run_dir.join("ticket-sealed.json")))
        .map_err(|e| error(format!("Cannot save the core's sealed ticket copy: {e}.")))?;
    if frozen {
        let marker = run_dir.join("ticket-lock.json.tmp");
        std::fs::write(
            &marker,
            json!({"schema":"adlc.ticket-lock/1","path":path}).to_string(),
        )
        .and_then(|()| std::fs::rename(marker, run_dir.join("ticket-lock.json")))
        .map_err(|e| error(format!("Cannot record ticket freeze boundary: {e}.")))?;
    }
    let mut seal =
        json!({"schema":"adlc.ticket-seal/1","path":path,"sha256":digest,"frozen":frozen});
    if let Some(fields) = fields {
        seal["runFields"] = fields.clone();
    }
    let temp = run_dir.join("ticket-seal.json.tmp");
    std::fs::write(&temp, format!("{}\n", seal))
        .and_then(|()| std::fs::rename(temp, run_dir.join("ticket-seal.json")))
        .map_err(|e| error(format!("Cannot record the core's ticket digest: {e}.")))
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
        .filter(|f| !hash(top, &f.path).is_ok_and(|sha| sha == f.sha256))
        .map(|f| f.path.clone())
        .collect()
}
pub fn frozen_paths(run_dir: &Path) -> Result<Vec<String>, PackError> {
    Ok(Frozen::load(run_dir)?
        .into_iter()
        .flat_map(|f| f.files)
        .map(|f| f.path)
        .collect())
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
