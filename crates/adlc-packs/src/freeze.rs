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
        let value = json!({"files":self.files.iter().map(|f| json!({"path":f.path,"sha256":f.sha256})).collect::<Vec<_>>()});
        let temp = run_dir.join("frozen.json.tmp");
        std::fs::write(&temp, format!("{value}\n"))
            .and_then(|()| std::fs::rename(temp, run_dir.join("frozen.json")))
            .map_err(|e| error(format!("Cannot save frozen.json: {e}.")))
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
