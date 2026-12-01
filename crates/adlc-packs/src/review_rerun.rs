//! The last review test rerun that ran the full `test.command` and passed.
//!
//! Build after review reuses that result only on the same tree, config and command.

use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Run-folder file for the last passing full review rerun.
const RERUN_FILE: &str = "review-full-rerun.json";
/// Run-folder file that names the rerun the last passing build reused.
const REUSED_FILE: &str = "build-reused-rerun.json";
const SCHEMA: &str = "adlc.review-rerun/1";

/// One review test rerun that ran the full configured test command and passed.
pub struct FullRerun<'a> {
    pub step: &'a str,
    pub round: u32,
    /// The tree the command ran on.
    pub tree: &'a str,
    pub command: &'a str,
}

/// Forget the last full review rerun. Every new review rerun starts here.
pub fn clear(run_dir: &Path) -> Result<(), PackError> {
    remove(run_dir, RERUN_FILE)
}

/// Keep a passing full review rerun for build.
pub fn save(top: &Path, run_dir: &Path, rerun: &FullRerun) -> Result<(), PackError> {
    let record = json!({
        "schema": SCHEMA,
        "step": rerun.step,
        "round": rerun.round,
        "tree": rerun.tree,
        "command": rerun.command,
        "full": true,
        "exit": 0,
        "configDigest": config_digest(top)?,
        "wrapperDigest": wrapper_digest(),
    });
    write(run_dir, RERUN_FILE, &record)
}

/// The saved rerun when it ran `command` on `tree` with the current config and
/// test wrapper. Any other state gives none, and build runs the command again.
pub(crate) fn reusable(
    top: &Path,
    run_dir: &Path,
    tree: &str,
    command: &str,
) -> Result<Option<Value>, PackError> {
    let Ok(bytes) = std::fs::read(run_dir.join(RERUN_FILE)) else {
        return Ok(None);
    };
    let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(None);
    };
    let matches = record["schema"] == SCHEMA
        && record["full"] == true
        && record["exit"] == 0
        && record["tree"] == tree
        && record["command"] == command
        && record["configDigest"] == config_digest(top)?
        && record["wrapperDigest"] == wrapper_digest();
    Ok(matches.then(|| {
        json!({
            "schema": SCHEMA,
            "reusedRerun": {"step": record["step"], "round": record["round"]},
            "tree": tree,
            "command": command,
            "full": true,
            "exit": 0,
            "configDigest": record["configDigest"],
        })
    }))
}

/// Remember which rerun the passing build reused, for its statement.
pub(crate) fn save_reused(run_dir: &Path, reused: &Value) -> Result<(), PackError> {
    write(run_dir, REUSED_FILE, reused)
}

pub(crate) fn clear_reused(run_dir: &Path) -> Result<(), PackError> {
    remove(run_dir, REUSED_FILE)
}

/// The marker of the last passing build that reused a review rerun, if any.
pub fn reused(run_dir: &Path) -> Result<Option<Value>, PackError> {
    match std::fs::read(run_dir.join(REUSED_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|_| {
            PackError::new(
                format!("Invalid {REUSED_FILE}."),
                format!("Delete {REUSED_FILE} from the run folder, then call done to rerun build."),
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PackError::new(
            format!("Cannot read {REUSED_FILE}: {error}."),
            "Make the run folder readable, then call done.",
        )),
    }
}

fn config_digest(top: &Path) -> Result<String, PackError> {
    match std::fs::read(top.join(".adlc/config.json")) {
        Ok(bytes) => Ok(format!(
            "sha256:{}",
            adlc_evidence::lower_hex(&Sha256::digest(bytes))
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok("none".into()),
        Err(error) => Err(PackError::new(
            format!("Cannot read .adlc/config.json: {error}."),
            "Make .adlc/config.json readable, then call done.",
        )),
    }
}

/// The wrapper changes how the test command runs, so a reuse needs the same one.
fn wrapper_digest() -> Value {
    std::env::var_os(crate::command::CARGO_TEST_WRAPPER_ENV)
        .filter(|value| !value.is_empty())
        .map_or(Value::Null, |value| {
            json!(format!(
                "sha256:{}",
                adlc_evidence::lower_hex(&Sha256::digest(value.as_encoded_bytes()))
            ))
        })
}

fn write(run_dir: &Path, name: &str, value: &Value) -> Result<(), PackError> {
    std::fs::write(run_dir.join(name), value.to_string()).map_err(|error| {
        PackError::new(
            format!("Cannot write {name}: {error}."),
            "Make the run folder writable, then call done.",
        )
    })
}

fn remove(run_dir: &Path, name: &str) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(name)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(PackError::new(
            format!("Cannot remove {name}: {error}."),
            "Make the run folder writable, then call done.",
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "adlc-review-rerun-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folders() -> (Dir, Dir) {
        let top = Dir::new("top");
        std::fs::create_dir_all(top.path().join(".adlc")).unwrap();
        std::fs::write(
            top.path().join(".adlc/config.json"),
            r#"{"test":{"command":"full"}}"#,
        )
        .unwrap();
        (top, Dir::new("run"))
    }

    fn save_full(top: &Path, run: &Path) {
        save(
            top,
            run,
            &FullRerun {
                step: "review",
                round: 2,
                tree: "tree-a",
                command: "full",
            },
        )
        .unwrap();
    }

    #[test]
    fn reuses_a_full_rerun_on_the_same_tree_config_and_command() {
        let (top, run) = folders();
        save_full(top.path(), run.path());
        let reused = reusable(top.path(), run.path(), "tree-a", "full")
            .unwrap()
            .unwrap();
        assert_eq!(reused["reusedRerun"], json!({"step":"review","round":2}));
        assert_eq!(reused["tree"], "tree-a");
        assert_eq!(reused["command"], "full");
        assert_eq!(reused["exit"], 0);
    }

    #[test]
    fn a_different_tree_or_command_is_not_reused() {
        let (top, run) = folders();
        save_full(top.path(), run.path());
        assert!(
            reusable(top.path(), run.path(), "tree-b", "full")
                .unwrap()
                .is_none()
        );
        assert!(
            reusable(top.path(), run.path(), "tree-a", "other")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_changed_config_is_not_reused() {
        let (top, run) = folders();
        save_full(top.path(), run.path());
        std::fs::write(
            top.path().join(".adlc/config.json"),
            r#"{"test":{"command":"full","scopes":[]}}"#,
        )
        .unwrap();
        assert!(
            reusable(top.path(), run.path(), "tree-a", "full")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_cleared_or_invalid_rerun_is_not_reused() {
        let (top, run) = folders();
        save_full(top.path(), run.path());
        clear(run.path()).unwrap();
        assert!(
            reusable(top.path(), run.path(), "tree-a", "full")
                .unwrap()
                .is_none()
        );
        std::fs::write(run.path().join(RERUN_FILE), "not json").unwrap();
        assert!(
            reusable(top.path(), run.path(), "tree-a", "full")
                .unwrap()
                .is_none()
        );
    }
}
