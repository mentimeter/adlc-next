//! Static check passes on the same tree (contract §11.1, "Static checks beside build's tests").
//!
//! A passing static command is kept in the run folder for the whole run. Any later step on
//! the same tree can reuse it: `test-first`, `build`, `static-checks` and mutation's
//! changed-file checks. A pass matches only when the binary, run base, work tree snapshot,
//! config, command, files and cwd are all the same.

use crate::{PackError, changes};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Run-folder file with the passes of the whole run.
const OVERLAP_FILE: &str = "static-overlap.json";
/// Run-folder file that names the passes that each step reused.
const REUSED_FILE: &str = "static-checks-reused.json";
/// The most passes kept in the run folder.
const MAX_PASSES: usize = 64;
/// The schema of the pass cache and of the reused evidence.
pub const SCHEMA: &str = "adlc.static-overlap/2";
/// The old single-record evidence schema, still read for earlier statements.
const SCHEMA_1: &str = "adlc.static-overlap/1";
/// The evidence name on the checked statements.
pub const EVIDENCE: &str = "reused-static-checks";

/// One static command to record after it passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PassInput {
    /// The check key, such as `rust/check`.
    pub check: String,
    /// The command id, which also names its log under `output/static-checks/`.
    pub id: String,
    pub command: String,
    /// The changed files that the check covered.
    pub files: Vec<String>,
    pub ms: u64,
}

/// One kept pass in `static-overlap.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pass {
    pub check: String,
    pub id: String,
    pub command: String,
    pub files: Vec<String>,
    /// The step that ran the command: `test-first`, `build`, `static-checks` or `mutation`.
    pub step: String,
    pub ms: u64,
    pub key: String,
    pub base: String,
    pub snapshot: String,
    pub config_digest: String,
}

/// The kept pass that `lookup` returns.
pub(crate) type StoredPass = Pass;

/// One pass that a step reused, for its statement evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReusedPass {
    pub check: String,
    pub command: String,
    pub ms: u64,
    /// The step that ran the command.
    pub from: String,
    pub config_digest: String,
}

impl ReusedPass {
    pub(crate) fn of(pass: &Pass) -> Self {
        Self {
            check: pass.check.clone(),
            command: pass.command.clone(),
            ms: pass.ms,
            from: pass.step.clone(),
            config_digest: pass.config_digest.clone(),
        }
    }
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

/// A 12-hex label of the tree and inputs of a run: the run base, binary version, config
/// digest and change snapshot digest. `None` when an input cannot be read.
pub fn tree_label(top: &Path, run_dir: &Path) -> Option<String> {
    let snapshot = changes::snapshot(top, run_dir).ok()?;
    tree_label_of(top, run_dir, &snapshot)
}

/// [`tree_label`] with a change snapshot that the caller already read.
pub(crate) fn tree_label_of(top: &Path, run_dir: &Path, snapshot: &Value) -> Option<String> {
    let base = changes::base(run_dir).ok()?;
    let config = config_digest(top).ok()?;
    let input = json!({
        "base": base,
        "binaryVersion": crate::binary_version(),
        "configDigest": config,
        "snapshot": snapshot_digest(snapshot),
    });
    let bytes = serde_json::to_vec(&input).unwrap_or_default();
    Some(
        adlc_evidence::lower_hex(&Sha256::digest(bytes))
            .chars()
            .take(12)
            .collect(),
    )
}

/// The canonical key of a pass: SHA-256 over the JSON of its inputs. `None` when
/// `.adlc/config.json` cannot be read.
pub(crate) fn key(
    top: &Path,
    _run_dir: &Path,
    base: &str,
    snapshot: &Value,
    command: &str,
    files: &[String],
) -> Option<String> {
    let config = config_digest(top).ok()?;
    let input = json!({
        "base": base,
        "binaryVersion": crate::binary_version(),
        "command": command,
        "configDigest": config,
        "cwd": ".",
        "files": files,
        "snapshot": snapshot_digest(snapshot),
    });
    let bytes = serde_json::to_vec(&input).unwrap_or_default();
    Some(adlc_evidence::lower_hex(&Sha256::digest(bytes)))
}

/// The pass record as JSON.
fn pass_json(pass: &Pass, binary_version: &str) -> Value {
    json!({
        "check": pass.check,
        "id": pass.id,
        "command": pass.command,
        "files": pass.files,
        "cwd": ".",
        "ms": pass.ms,
        "step": pass.step,
        "binaryVersion": binary_version,
        "base": pass.base,
        "snapshot": pass.snapshot,
        "configDigest": pass.config_digest,
        "key": pass.key,
    })
}

/// Reads a pass record from JSON, requiring every field.
fn parse_pass(value: &Value) -> Option<(Pass, String)> {
    let files = value["files"]
        .as_array()?
        .iter()
        .map(|file| file.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    let binary_version = value["binaryVersion"].as_str()?.to_owned();
    let pass = Pass {
        check: value["check"].as_str()?.to_owned(),
        id: value["id"].as_str()?.to_owned(),
        command: value["command"].as_str()?.to_owned(),
        files,
        step: value["step"].as_str()?.to_owned(),
        ms: value["ms"].as_u64()?,
        key: value["key"].as_str()?.to_owned(),
        base: value["base"].as_str()?.to_owned(),
        snapshot: value["snapshot"].as_str()?.to_owned(),
        config_digest: value["configDigest"].as_str()?.to_owned(),
    };
    if value["cwd"] != "." {
        return None;
    }
    Some((pass, binary_version))
}

/// Reads the valid pass entries of `static-overlap.json`. Anything else gives an empty list.
fn load_passes(run_dir: &Path) -> Vec<Value> {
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
    if record["schema"] != SCHEMA {
        return Vec::new();
    }
    let Some(passes) = record["passes"].as_array() else {
        return Vec::new();
    };
    if passes.iter().any(|pass| parse_pass(pass).is_none()) {
        return Vec::new();
    }
    passes.clone()
}

/// Keeps one passing static command in the run-scoped cache. A pass with the same key is
/// replaced, and when the cache holds 64 passes the oldest is dropped. A failed write keeps
/// nothing extra, so no check is skipped, and it never refuses.
pub(crate) fn record(
    top: &Path,
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    step: &str,
    pass: &PassInput,
) -> bool {
    let Some(key) = key(top, run_dir, base, snapshot, &pass.command, &pass.files) else {
        return false;
    };
    let Ok(config) = config_digest(top) else {
        return false;
    };
    let entry = Pass {
        check: pass.check.clone(),
        id: pass.id.clone(),
        command: pass.command.clone(),
        files: pass.files.clone(),
        step: step.to_owned(),
        ms: pass.ms,
        key: key.clone(),
        base: base.to_owned(),
        snapshot: snapshot_digest(snapshot),
        config_digest: config,
    };
    let mut passes = load_passes(run_dir);
    passes.retain(|existing| existing["key"] != key.as_str());
    passes.push(pass_json(&entry, crate::binary_version()));
    if passes.len() > MAX_PASSES {
        let drop = passes.len() - MAX_PASSES;
        passes.drain(0..drop);
    }
    let record = json!({
        "schema": SCHEMA,
        "passes": passes,
    });
    let path = run_dir.join(OVERLAP_FILE);
    if adlc_evidence::write_atomic(&path, record.to_string().as_bytes()).is_err() {
        let _ = std::fs::remove_file(&path);
        return false;
    }
    true
}

/// The kept pass for `check_key` when every input matches exactly. Any other state gives
/// none, and the caller runs the command: a missing file, a link or another non-regular
/// file, bytes that do not parse, an unknown schema or a config that cannot be read. The
/// cache never refuses a check.
pub(crate) fn lookup(
    top: &Path,
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    check_key: &str,
    command: &str,
    files: &[String],
) -> Option<StoredPass> {
    let config = config_digest(top).ok()?;
    let expected = key(top, run_dir, base, snapshot, command, files)?;
    let snapshot_digest = snapshot_digest(snapshot);
    let path = run_dir.join(OVERLAP_FILE);
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let record = serde_json::from_slice::<Value>(&bytes).ok()?;
    if record["schema"] != SCHEMA {
        return None;
    }
    let passes = record["passes"].as_array()?;
    let parsed: Vec<(Pass, String)> = passes.iter().map(parse_pass).collect::<Option<Vec<_>>>()?;
    parsed.into_iter().find_map(|(pass, binary_version)| {
        (pass.key == expected
            && binary_version == crate::binary_version()
            && pass.check == check_key
            && pass.command == command
            && pass.files == files
            && pass.base == base
            && pass.snapshot == snapshot_digest
            && pass.config_digest == config)
            .then_some(pass)
    })
}

pub(crate) fn clear_reused(run_dir: &Path) -> Result<(), PackError> {
    remove(run_dir, REUSED_FILE)
}

/// Remember which passes a step reused on `tree`, for its statement. `step` is the step
/// that reused the passes. The records of other steps stay until the next step clears them.
pub(crate) fn save_reused(
    run_dir: &Path,
    step: &str,
    tree: &str,
    reused: &[ReusedPass],
) -> Result<(), PackError> {
    if reused.is_empty() {
        return Ok(());
    }
    let mut records = match std::fs::read(run_dir.join(REUSED_FILE)) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| value["records"].as_array().cloned())
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    records.retain(|record| record["reusedBy"] != step);
    let mut groups: Vec<(String, String, Vec<&ReusedPass>)> = Vec::new();
    for pass in reused {
        if let Some((_, _, items)) = groups
            .iter_mut()
            .find(|(from, config, _)| from == &pass.from && config == &pass.config_digest)
        {
            items.push(pass);
        } else {
            groups.push((pass.from.clone(), pass.config_digest.clone(), vec![pass]));
        }
    }
    for (from, config, items) in groups {
        let checks: Vec<Value> = items
            .iter()
            .map(|pass| {
                json!({
                    "check": pass.check,
                    "command": pass.command,
                    "ms": pass.ms,
                    "step": pass.from,
                })
            })
            .collect();
        records.push(json!({
            "reusedBy": step,
            "schema": SCHEMA,
            "step": from,
            "tree": tree,
            "configDigest": config,
            "checks": checks,
        }));
    }
    let record = json!({"records": records});
    write(run_dir, REUSED_FILE, &record)
}

/// The record of the passes that `step` reused, if any. The old single-object schema `/1`
/// is still read for statements recorded before the run-scoped cache.
pub fn reused(run_dir: &Path, step: &str) -> Result<Option<Value>, PackError> {
    let bytes = match std::fs::read(run_dir.join(REUSED_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(PackError::new(
                format!("Cannot read {REUSED_FILE}: {error}."),
                "Make the run folder readable, then call done.",
            ));
        }
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        PackError::new(
            format!("Invalid {REUSED_FILE}."),
            format!(
                "Delete {REUSED_FILE} from the run folder, then call done to rerun static checks."
            ),
        )
    })?;
    if let Some(records) = value["records"].as_array() {
        let mut matching = records.iter().filter(|record| {
            record["reusedBy"]
                .as_str()
                .map_or_else(|| record["step"] == step, |reused_by| reused_by == step)
        });
        let Some(first) = matching.next() else {
            return Ok(None);
        };
        let mut record = first.clone();
        if let Some(object) = record.as_object_mut() {
            object.remove("reusedBy");
            let mut checks = object
                .get("checks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for other in matching {
                checks.extend(other["checks"].as_array().cloned().unwrap_or_default());
            }
            object.insert("checks".into(), Value::Array(checks));
        }
        return Ok(Some(record));
    }
    if value["schema"] == SCHEMA_1 {
        let stored = value["step"].as_str().unwrap_or_default();
        return Ok(
            (stored == step || (stored == "build" && step == "static-checks")).then_some(value),
        );
    }
    Ok(None)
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

    fn pass() -> PassInput {
        PassInput {
            check: "rust/check".into(),
            id: "rust-check".into(),
            command: "cargo check".into(),
            files: vec!["src/lib.rs".into()],
            ms: 1200,
        }
    }

    fn snapshot(sha: &str) -> Value {
        json!({"files":[{"path":"src/lib.rs","sha256":sha}]})
    }

    fn record_default(top: &Path, run: &Path, snap: &Value) -> bool {
        record(top, run, "base-a", snap, "build", &pass())
    }

    type Query = (String, Value, String, Vec<String>);
    type Change = Box<dyn Fn(&Path, &Path, &mut Query)>;

    #[test]
    fn a_pass_reuses_only_when_every_input_matches() {
        // Each row: the name, the change to the lookup inputs or the cache, and whether the
        // lookup finds the pass.
        let rows: [(&str, Change, bool); 7] = [
            ("all inputs match", Box::new(|_, _, _| {}), true),
            (
                "another command",
                Box::new(|_, _, query| query.2 = "cargo test".into()),
                false,
            ),
            (
                "other files",
                Box::new(|_, _, query| query.3 = vec!["src/lib.rs".into(), "src/main.rs".into()]),
                false,
            ),
            (
                "another base",
                Box::new(|_, _, query| query.0 = "base-b".into()),
                false,
            ),
            (
                "another snapshot",
                Box::new(|_, _, query| query.1 = snapshot("b")),
                false,
            ),
            (
                "another config",
                Box::new(|top, _, _| {
                    std::fs::write(
                        top.join(".adlc/config.json"),
                        r#"{"test":{"command":"other"}}"#,
                    )
                    .unwrap();
                }),
                false,
            ),
            (
                "another binary version",
                Box::new(|_, run, _| {
                    // Rewrite the stored binaryVersion, as a cache from another binary has.
                    let path = run.join(OVERLAP_FILE);
                    let mut value: Value =
                        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    value["passes"][0]["binaryVersion"] = json!("older");
                    std::fs::write(&path, value.to_string()).unwrap();
                }),
                false,
            ),
        ];
        for (name, change, hits) in rows {
            let (top, run) = folders();
            let snap = snapshot("a");
            assert!(record_default(&top, &run, &snap), "{name}");
            let mut query: Query = (
                "base-a".into(),
                snap,
                "cargo check".into(),
                vec!["src/lib.rs".into()],
            );
            change(&top, &run, &mut query);
            let hit = lookup(
                &top,
                &run,
                &query.0,
                &query.1,
                "rust/check",
                &query.2,
                &query.3,
            );
            assert_eq!(hit.is_some(), hits, "{name}");
        }
    }

    #[test]
    fn an_unknown_or_old_schema_reuses_nothing() {
        let (top, run) = folders();
        assert!(record_default(&top, &run, &snapshot("a")));
        let path = run.join(OVERLAP_FILE);
        let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["schema"] = json!(SCHEMA_1);
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snapshot("a"),
                "rust/check",
                "cargo check",
                &["src/lib.rs".into()]
            )
            .is_none()
        );
        value["schema"] = json!("adlc.static-overlap/9");
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snapshot("a"),
                "rust/check",
                "cargo check",
                &["src/lib.rs".into()]
            )
            .is_none()
        );
    }

    #[test]
    fn record_replaces_a_same_key_pass_and_drops_the_oldest_over_64() {
        let (top, run) = folders();
        let snap = snapshot("a");
        assert!(record_default(&top, &run, &snap));
        let mut newer = pass();
        newer.ms = 3;
        assert!(record(&top, &run, "base-a", &snap, "static-checks", &newer));
        let file: Value =
            serde_json::from_slice(&std::fs::read(run.join(OVERLAP_FILE)).unwrap()).unwrap();
        assert_eq!(file["schema"], SCHEMA);
        assert_eq!(file["passes"].as_array().unwrap().len(), 1);
        assert_eq!(file["passes"][0]["ms"], 3);
        assert_eq!(file["passes"][0]["step"], "static-checks");
        assert_eq!(file["passes"][0]["cwd"], ".");
        for index in 0..64 {
            let mut next = pass();
            next.command = format!("cargo check --package p{index}");
            assert!(record(&top, &run, "base-a", &snap, "build", &next));
        }
        let file: Value =
            serde_json::from_slice(&std::fs::read(run.join(OVERLAP_FILE)).unwrap()).unwrap();
        assert_eq!(file["passes"].as_array().unwrap().len(), 64);
        // The oldest entry (the replaced key) is gone.
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snap,
                "rust/check",
                "cargo check",
                &["src/lib.rs".into()]
            )
            .is_none()
        );
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snap,
                "rust/check",
                "cargo check --package p63",
                &["src/lib.rs".into()]
            )
            .is_some()
        );
    }

    #[test]
    fn a_bad_cache_reuses_nothing_and_refuses_nothing() {
        for (name, damage) in [
            ("garbage", "not json".to_owned()),
            (
                "wrong schema",
                json!({"schema":SCHEMA_1,"passes":[]}).to_string(),
            ),
            ("no passes", json!({"schema":SCHEMA}).to_string()),
            (
                "bad pass",
                json!({"schema":SCHEMA,"passes":[{"check":"rust/check"}]}).to_string(),
            ),
        ] {
            let (top, run) = folders();
            assert!(record_default(&top, &run, &snapshot("a")), "{name}");
            std::fs::write(run.join(OVERLAP_FILE), &damage).unwrap();
            assert!(
                lookup(
                    &top,
                    &run,
                    "base-a",
                    &snapshot("a"),
                    "rust/check",
                    "cargo check",
                    &["src/lib.rs".into()]
                )
                .is_none(),
                "{name}"
            );
            // Recording on a damaged file still writes a valid cache and never refuses.
            assert!(record_default(&top, &run, &snapshot("a")), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_or_foldered_cache_reuses_nothing_and_refuses_nothing() {
        let (top, run) = folders();
        let elsewhere = Scratch::temp("static-overlap-elsewhere");
        assert!(record_default(&top, &elsewhere, &snapshot("a")));
        std::os::unix::fs::symlink(elsewhere.join(OVERLAP_FILE), run.join(OVERLAP_FILE)).unwrap();
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snapshot("a"),
                "rust/check",
                "cargo check",
                &["src/lib.rs".into()]
            )
            .is_none()
        );
        clear_reused(&run).unwrap();
        std::fs::remove_file(run.join(OVERLAP_FILE)).unwrap();
        std::fs::create_dir(run.join(OVERLAP_FILE)).unwrap();
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snapshot("a"),
                "rust/check",
                "cargo check",
                &["src/lib.rs".into()]
            )
            .is_none()
        );
        // A folder in the way keeps nothing and does not fail.
        assert!(!record_default(&top, &run, &snapshot("a")));
    }

    #[test]
    fn an_unreadable_config_gives_no_key_and_no_pass() {
        let (top, run) = folders();
        assert!(record_default(&top, &run, &snapshot("a")));
        std::fs::remove_file(top.join(".adlc/config.json")).unwrap();
        std::fs::create_dir(top.join(".adlc/config.json")).unwrap();
        assert!(key(&top, &run, "base-a", &snapshot("a"), "cargo check", &[]).is_none());
        assert!(
            lookup(
                &top,
                &run,
                "base-a",
                &snapshot("a"),
                "rust/check",
                "cargo check",
                &["src/lib.rs".into()]
            )
            .is_none()
        );
        assert!(!record_default(&top, &run, &snapshot("a")));
    }

    fn reused_pass() -> ReusedPass {
        ReusedPass {
            check: "rust/check".into(),
            command: "cargo check".into(),
            ms: 1200,
            from: "build".into(),
            config_digest: "sha256:config".into(),
        }
    }

    #[test]
    fn evidence_names_the_reusing_step_the_runner_tree_and_each_time() {
        let (_, run) = folders();
        let mut other = reused_pass();
        other.check = "typescript/typecheck".into();
        other.from = "test-first".into();
        save_reused(
            &run,
            "static-checks",
            "tree-a",
            &[reused_pass(), other.clone()],
        )
        .unwrap();
        let record = reused(&run, "static-checks").unwrap().unwrap();
        assert_eq!(
            record,
            json!({
                "schema": SCHEMA,
                "step": "build",
                "tree": "tree-a",
                "configDigest": "sha256:config",
                "checks": [
                    {"check":"rust/check","command":"cargo check","ms":1200,"step":"build"},
                    {"check":"typescript/typecheck","command":"cargo check","ms":1200,"step":"test-first"},
                ],
            })
        );
        assert!(reused(&run, "build").unwrap().is_none());
        // Another step's record stays until the next step clears the file.
        let mut from_build = reused_pass();
        from_build.check = "python/typecheck".into();
        save_reused(&run, "build", "tree-b", &[from_build]).unwrap();
        assert_eq!(
            reused(&run, "static-checks").unwrap().unwrap()["checks"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            reused(&run, "build").unwrap().unwrap()["checks"][0]["step"],
            "build"
        );
        clear_reused(&run).unwrap();
        assert!(reused(&run, "static-checks").unwrap().is_none());
        assert!(reused(&run, "build").unwrap().is_none());
    }

    #[test]
    fn old_single_object_evidence_is_still_read() {
        let (_, run) = folders();
        let old = json!({
            "schema": "adlc.static-overlap/1",
            "step": "build",
            "tree": "tree-old",
            "configDigest": "none",
            "checks": [{"check":"rust/check","command":"cargo check","ms":5}],
        });
        std::fs::write(run.join(REUSED_FILE), old.to_string()).unwrap();
        assert_eq!(reused(&run, "static-checks").unwrap().unwrap(), old);
        assert_eq!(reused(&run, "build").unwrap().unwrap(), old);
        assert!(reused(&run, "mutation").unwrap().is_none());
    }

    #[test]
    fn no_reused_pass_writes_no_record() {
        let (_, run) = folders();
        save_reused(&run, "build", "tree", &[]).unwrap();
        assert!(reused(&run, "build").unwrap().is_none());
    }
}
