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
    let bytes = std::fs::read(top.join(path)).map_err(|e| {
        PackError::new(
            format!("Cannot read frozen file `{path}`: {e}."),
            format!("Make `{path}` readable, then call done again."),
        )
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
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
    pub fn save(&self, run_dir: &Path) -> Result<(), PackError> {
        self.save_with_fields(run_dir, None)
    }
    fn save_with_fields(&self, run_dir: &Path, fields: Option<&Value>) -> Result<(), PackError> {
        let value = json!({"files":self.files.iter().map(|f| json!({"path":f.path,"sha256":f.sha256})).collect::<Vec<_>>()});
        let temp = run_dir.join("frozen.json.tmp");
        std::fs::write(&temp, format!("{value}\n"))
            .and_then(|()| std::fs::rename(temp, run_dir.join("frozen.json")))
            .map_err(|e| error(format!("Cannot save frozen.json: {e}.")))?;
        for file in &self.files {
            if is_ticket(&file.path) {
                save_ticket_seal(run_dir, &file.path, &file.sha256, true, fields)?;
            }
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
}

fn ticket_path(run: &str) -> String {
    format!(".adlc/changes/{run}/ticket.json")
}
fn is_ticket(path: &str) -> bool {
    path.starts_with(".adlc/changes/")
        && path.ends_with("/ticket.json")
        && path.split('/').count() == 4
}
fn ticket_changed(path: &str) -> PackError {
    PackError::new(
        format!("Frozen ticket `{path}` changed after test-first."),
        format!(
            "Restore {path}; only the core may change it after test-first outside an authorized planner-writing step. Then call done again."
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
            return Err(sealed_ticket_changed(&path));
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
fn sealed_ticket_changed(path: &str) -> PackError {
    PackError::new(
        format!("Sealed ticket `{path}` changed outside a planner-writing step."),
        format!(
            "Restore {path}; only the core may change it outside planner-writing steps. Then call done again."
        ),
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
pub fn verify_planning_ticket(_top: &Path, run: &str, run_dir: &Path) -> Result<(), PackError> {
    let path = ticket_path(run);
    let locked = ticket_locked(run_dir, &path)?;
    if let Some(file) = Frozen::load(run_dir)?
        .into_iter()
        .flat_map(|f| f.files)
        .find(|f| f.path == path)
    {
        verify_seal_state(run_dir, &file)?;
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
    let digest = hash(top, &path)?;
    if let Some(mut frozen) = Frozen::load(run_dir)?
        && let Some(file) = frozen.files.iter_mut().find(|f| f.path == path)
    {
        file.sha256 = digest;
        return frozen.save(run_dir);
    }
    save_ticket_seal(run_dir, &path, &digest, false, None)
}
pub fn core_run_fields(run_dir: &Path) -> Result<Option<Value>, PackError> {
    Ok(load_ticket_seal(run_dir)?.and_then(|seal| seal.get("runFields").cloned()))
}
fn verify_ticket_file(top: &Path, run_dir: &Path, file: &FrozenFile) -> Result<(), PackError> {
    verify_seal_state(run_dir, file)?;
    if !hash(top, &file.path).is_ok_and(|digest| digest == file.sha256) {
        return Err(ticket_changed(&file.path));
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
    digest: &str,
    frozen: bool,
    fields: Option<&Value>,
) -> Result<(), PackError> {
    let previous_fields = core_run_fields(run_dir)?;
    let fields = fields.or(previous_fields.as_ref());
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
/// The digest is recorded even during planning; a frozen ticket is re-sealed too.
pub fn seal_ticket(
    top: &Path,
    run: &str,
    run_dir: &Path,
    written: &adlc_ticket::ticket::Write,
) -> Result<(), PackError> {
    let path = ticket_path(run);
    let locked = ticket_locked(run_dir, &path)?;
    if !hash(top, &path).is_ok_and(|digest| digest == written.sha256()) {
        return Err(ticket_changed(&path));
    }
    if let Some(mut frozen) = Frozen::load(run_dir)?
        && let Some(file) = frozen.files.iter_mut().find(|file| file.path == path)
    {
        verify_seal_state(run_dir, file)?;
        if file.sha256 != written.previous_sha256() {
            return Err(ticket_changed(&path));
        }
        file.sha256 = written.sha256().into();
        return frozen.save_with_fields(run_dir, written.run_fields());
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
        return Err(sealed_ticket_changed(&path));
    }
    save_ticket_seal(
        run_dir,
        &path,
        written.sha256(),
        false,
        written.run_fields(),
    )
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
