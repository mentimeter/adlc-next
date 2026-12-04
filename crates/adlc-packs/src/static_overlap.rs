//! Static checks that ran beside build's tests (contract §11.1, "Static checks beside build's tests").
//!
//! Build runs the shipped static commands of the packs on a second thread while its test
//! command and done-when checks run. When build passes, it keeps each static command that
//! passed. `static-checks` reuses a kept pass only on the same files, config and command.

use crate::PackError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Run-folder file for the static commands that passed beside the last passing build.
const OVERLAP_FILE: &str = "static-overlap.json";
/// Run-folder file that names the passes the last `static-checks` check reused.
const REUSED_FILE: &str = "static-checks-reused.json";
pub const SCHEMA: &str = "adlc.static-overlap/1";
/// The evidence name on the `static-checks` statement.
pub const EVIDENCE: &str = "reused-static-checks";

/// One shipped static command that passed beside build's tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passed {
    /// The check key, such as `rust/clippy`.
    pub check: String,
    /// The command id, which also names its log under `output/static-checks/`.
    pub id: String,
    pub command: String,
    /// The changed files that the check covered.
    pub files: Vec<String>,
    pub ms: u64,
}

/// The digest of a change snapshot: the changed paths and their content.
pub(crate) fn snapshot_digest(snapshot: &Value) -> String {
    let bytes = serde_json::to_vec(snapshot).unwrap_or_default();
    format!(
        "sha256:{}",
        adlc_evidence::lower_hex(&Sha256::digest(bytes))
    )
}

/// The digest of `.adlc/config.json`, or `none` without the file.
fn config_digest(top: &Path) -> Result<String, PackError> {
    match adlc_paths::config::read_regular(&top.join(".adlc/config.json")) {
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

/// Forget the passes of the last build. Every build check starts here. The cache never
/// refuses a check: a file that cannot be removed is still keyed by the files it ran on.
pub(crate) fn clear(run_dir: &Path) {
    let _ = std::fs::remove_file(run_dir.join(OVERLAP_FILE));
}

/// Keep the passes of a passing build for `static-checks`. `snapshot` is the change
/// snapshot that the static commands started on. A failed write keeps nothing, so
/// `static-checks` runs every command; the cache never refuses a check.
pub(crate) fn save(top: &Path, run_dir: &Path, snapshot: &Value, passed: &[Passed]) {
    if passed.is_empty() {
        return;
    }
    let Ok(config) = config_digest(top) else {
        return;
    };
    let checks: Vec<Value> = passed
        .iter()
        .map(|p| json!({"check":p.check,"id":p.id,"command":p.command,"files":p.files,"ms":p.ms}))
        .collect();
    let record = json!({
        "schema": SCHEMA,
        "snapshot": snapshot_digest(snapshot),
        "configDigest": config,
        "checks": checks,
    });
    let path = run_dir.join(OVERLAP_FILE);
    let temporary = run_dir.join(format!("{OVERLAP_FILE}.tmp"));
    let _ = std::fs::remove_file(&temporary);
    if std::fs::write(&temporary, record.to_string()).is_err()
        || std::fs::rename(&temporary, &path).is_err()
    {
        let _ = std::fs::remove_file(&temporary);
        let _ = std::fs::remove_file(&path);
    }
}

/// The kept passes when they ran on the files of `snapshot` with the current config.
/// Any other state gives none, and `static-checks` runs every command: a missing file,
/// a link or another non-regular file, bytes that do not parse, an unknown schema or a
/// config that cannot be read. The cache never refuses a check.
pub(crate) fn reusable(top: &Path, run_dir: &Path, snapshot: &Value) -> Vec<Passed> {
    let path = run_dir.join(OVERLAP_FILE);
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    let Ok(config) = config_digest(top) else {
        return Vec::new();
    };
    if record["schema"] != SCHEMA
        || record["snapshot"] != snapshot_digest(snapshot).as_str()
        || record["configDigest"] != config.as_str()
    {
        return Vec::new();
    }
    record["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|check| {
            Some(Passed {
                check: check["check"].as_str()?.into(),
                id: check["id"].as_str()?.into(),
                command: check["command"].as_str()?.into(),
                files: check["files"]
                    .as_array()?
                    .iter()
                    .map(|file| file.as_str().map(str::to_owned))
                    .collect::<Option<_>>()?,
                ms: check["ms"].as_u64()?,
            })
        })
        .collect()
}

pub(crate) fn clear_reused(run_dir: &Path) -> Result<(), PackError> {
    remove(run_dir, REUSED_FILE)
}

/// Remember which passes `static-checks` reused on `tree`, for its statement.
pub(crate) fn save_reused(
    top: &Path,
    run_dir: &Path,
    tree: &str,
    reused: &[Passed],
) -> Result<(), PackError> {
    if reused.is_empty() {
        return Ok(());
    }
    let checks: Vec<Value> = reused
        .iter()
        .map(|p| json!({"check":p.check,"command":p.command,"ms":p.ms}))
        .collect();
    let record = json!({
        "schema": SCHEMA,
        "step": "build",
        "tree": tree,
        "configDigest": config_digest(top)?,
        "checks": checks,
    });
    write(run_dir, REUSED_FILE, &record)
}

/// The passes that the last `static-checks` check reused, if any.
pub fn reused(run_dir: &Path) -> Result<Option<Value>, PackError> {
    match std::fs::read(run_dir.join(REUSED_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|_| {
            PackError::new(
                format!("Invalid {REUSED_FILE}."),
                format!(
                    "Delete {REUSED_FILE} from the run folder, then call done to rerun static checks."
                ),
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PackError::new(
            format!("Cannot read {REUSED_FILE}: {error}."),
            "Make the run folder readable, then call done.",
        )),
    }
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
    use adlc_conformance::fixture::Scratch;

    fn folders() -> (Scratch, Scratch) {
        let top = Scratch::temp("static-overlap-top");
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            r#"{"test":{"command":"full"}}"#,
        )
        .unwrap();
        (top, Scratch::temp("static-overlap-run"))
    }

    fn pass(id: &str) -> Passed {
        Passed {
            check: format!("rust/{id}"),
            id: format!("rust-{id}"),
            command: format!("cargo {id}"),
            files: vec!["src/lib.rs".into()],
            ms: 1200,
        }
    }

    fn snapshot(sha: &str) -> Value {
        json!({"files":[{"path":"src/lib.rs","sha256":sha}]})
    }

    #[test]
    fn reuses_passes_on_the_same_files_and_config() {
        let (top, run) = folders();
        save(&top, &run, &snapshot("a"), &[pass("clippy"), pass("fmt")]);
        assert_eq!(
            reusable(&top, &run, &snapshot("a")),
            vec![pass("clippy"), pass("fmt")]
        );
    }

    #[test]
    fn other_files_or_config_reuse_nothing() {
        let (top, run) = folders();
        save(&top, &run, &snapshot("a"), &[pass("clippy")]);
        assert!(reusable(&top, &run, &snapshot("b")).is_empty());
        std::fs::write(
            top.join(".adlc/config.json"),
            r#"{"test":{"command":"other"}}"#,
        )
        .unwrap();
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
    }

    #[test]
    fn clear_and_a_bad_record_reuse_nothing() {
        let (top, run) = folders();
        save(&top, &run, &snapshot("a"), &[pass("clippy")]);
        clear(&run);
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
        std::fs::write(run.join(OVERLAP_FILE), "not json").unwrap();
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
        let mut wrong = json!({"schema":"adlc.static-overlap/0"});
        wrong["snapshot"] = json!(snapshot_digest(&snapshot("a")));
        std::fs::write(run.join(OVERLAP_FILE), wrong.to_string()).unwrap();
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_cache_or_a_folder_reuses_nothing_and_refuses_nothing() {
        let (top, run) = folders();
        let elsewhere = Scratch::temp("static-overlap-elsewhere");
        save(&top, &elsewhere, &snapshot("a"), &[pass("clippy")]);
        std::os::unix::fs::symlink(elsewhere.join(OVERLAP_FILE), run.join(OVERLAP_FILE)).unwrap();
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
        clear(&run);
        std::fs::create_dir(run.join(OVERLAP_FILE)).unwrap();
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
        // A folder in the way keeps nothing and does not fail.
        clear(&run);
        save(&top, &run, &snapshot("a"), &[pass("clippy")]);
        assert!(reusable(&top, &run, &snapshot("a")).is_empty());
    }

    #[test]
    fn no_pass_writes_no_record() {
        let (top, run) = folders();
        save(&top, &run, &snapshot("a"), &[]);
        assert!(!run.join(OVERLAP_FILE).exists());
        save_reused(&top, &run, "tree", &[]).unwrap();
        assert!(reused(&run).unwrap().is_none());
    }

    #[test]
    fn reused_record_names_build_the_tree_and_each_check_time() {
        let (top, run) = folders();
        save_reused(&top, &run, "tree-a", &[pass("clippy")]).unwrap();
        let record = reused(&run).unwrap().unwrap();
        assert_eq!(record["schema"], SCHEMA);
        assert_eq!(record["step"], "build");
        assert_eq!(record["tree"], "tree-a");
        assert_eq!(
            record["checks"],
            json!([{"check":"rust/clippy","command":"cargo clippy","ms":1200}])
        );
        clear_reused(&run).unwrap();
        assert!(reused(&run).unwrap().is_none());
    }
}
