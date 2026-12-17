//! The packs whose baseline `syntaxCheck` the last passing static checks cover (contract,
//! "Mutation: the static checks as the baseline syntax check").
//!
//! A static check that sets `coversSyntaxCheck` checks at least what the pack's `syntaxCheck`
//! checks. When its shipped command passed in its root form, `static-checks` keeps the pack.
//! Mutation skips that pack's baseline `syntaxCheck` only when the binary, the run base, the
//! tree, the pack's `syntaxCheck` and the covering command are all the same.
use super::*;

/// The run-folder file of the covered packs.
const FILE: &str = "syntax-covered.json";
/// The schema of that file. A file with another schema is never read.
const SCHEMA: &str = "adlc.syntax-covered/1";

/// The shipped command of the static check of `pack` that covers its `syntaxCheck`.
pub(crate) fn covering(pack: &Pack) -> Option<&str> {
    pack.syntax_check.as_ref()?;
    pack.static_checks
        .iter()
        .find(|check| check.covers_syntax_check)
        .map(|check| check.command.as_str())
}

/// Forgets the packs of the last static checks. Every static-checks check starts here.
pub(crate) fn clear(run_dir: &Path) {
    let _ = fs::remove_file(run_dir.join(FILE));
}

/// Keeps the packs whose covering command passed on the tree of `snapshot`. A failed write
/// keeps nothing, so mutation runs each baseline syntax check.
pub(crate) fn save(top: &Path, run_dir: &Path, base: &str, snapshot: &Value, packs: &[&Pack]) {
    let covered = packs
        .iter()
        .filter_map(|pack| {
            Some((
                pack.id.clone(),
                json!({
                    "syntaxCheck": pack.syntax_check.as_deref()?,
                    "coveredBy": covering(pack)?,
                }),
            ))
        })
        .collect::<serde_json::Map<_, _>>();
    if covered.is_empty() {
        return;
    }
    let record = json!({
        "schema": SCHEMA,
        "binaryVersion": crate::binary_version(),
        "base": base,
        "tree": build_baseline::tree(top, snapshot),
        "packs": covered,
    });
    let path = run_dir.join(FILE);
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = fs::remove_file(&path);
    }
}

/// True when the last static checks cover the baseline syntax check of `pack` on this tree.
/// A file that cannot be read, is not a regular file, has another schema or other inputs
/// covers nothing.
pub(crate) fn covers(
    top: &Path,
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    pack: &Pack,
) -> bool {
    let path = run_dir.join(FILE);
    if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return false;
    }
    let Some(record) = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return false;
    };
    let entry = &record["packs"][pack.id.as_str()];
    record["schema"] == SCHEMA
        && record["binaryVersion"] == crate::binary_version()
        && record["base"] == base
        && record["tree"] == build_baseline::tree(top, snapshot).as_str()
        && pack
            .syntax_check
            .as_deref()
            .is_some_and(|syntax| entry["syntaxCheck"] == syntax)
        && covering(pack).is_some_and(|command| entry["coveredBy"] == command)
}
