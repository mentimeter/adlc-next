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

/// Forgets the packs of the last static checks. Every static-checks check starts here.
pub(crate) fn clear(run_dir: &Path) {
    let _ = fs::remove_file(run_dir.join(FILE));
}

/// Keeps each pack whose covering command passed on the tree of `snapshot`. `packs` gives
/// the pack and the command that actually ran and covered its `syntaxCheck`. A failed write
/// keeps nothing, so mutation runs each baseline syntax check.
pub(crate) fn save(
    top: &Path,
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    packs: &[(&Pack, String)],
) {
    let covered = packs
        .iter()
        .filter_map(|(pack, command)| {
            Some((
                pack.id.clone(),
                json!({
                    "syntaxCheck": pack.syntax_check.as_deref()?,
                    "coveredBy": command,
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

/// The commands that cover the `syntaxCheck` of `pack` now, from the run's config at its
/// config commit: the shipped command of the pack's `coversSyntaxCheck` check, and the
/// command of each repository check whose `covers` names it, directly or through other
/// checks. A replaced pack command does not cover.
fn covering_commands(top: &Path, run_dir: &Path, base: &str, pack: &Pack) -> Vec<String> {
    let Some(covering) = pack
        .static_checks
        .iter()
        .find(|check| check.covers_syntax_check)
    else {
        return Vec::new();
    };
    let at = config::At::Run(run_dir);
    let Ok(packs) = manifest::builtin() else {
        return Vec::new();
    };
    let Ok(overrides) = config::static_checks(top, at, packs) else {
        return Vec::new();
    };
    let Ok(repository) = config::repository_checks(top, at) else {
        return Vec::new();
    };
    let key = format!("{}/{}", pack.id, covering.id);
    let mut covered = BTreeSet::from([key]);
    let mut added = true;
    while added {
        added = false;
        for check in &pack.static_checks {
            let check_key = format!("{}/{}", pack.id, check.id);
            if !covered.contains(&check_key)
                && check.covers.iter().any(|target| covered.contains(target))
            {
                covered.insert(check_key);
                added = true;
            }
        }
        for check in &repository {
            let check_key = check.key();
            if !covered.contains(&check_key)
                && check.covers.iter().any(|target| covered.contains(target))
            {
                covered.insert(check_key);
                added = true;
            }
        }
    }
    let resolver = crate::static_commands::Resolver::new(top, base, &overrides);
    let mut commands = Vec::new();
    for check in &pack.static_checks {
        let check_key = format!("{}/{}", pack.id, check.id);
        if !covered.contains(&check_key) {
            continue;
        }
        let resolved = resolver.resolve(&check_key, check);
        if resolved.source == crate::static_commands::Source::Pack {
            commands.push(resolved.command.into_owned());
        }
    }
    for check in &repository {
        if covered.contains(&check.key()) {
            commands.push(check.command.clone());
        }
    }
    commands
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
        && entry["coveredBy"].as_str().is_some_and(|command| {
            covering_commands(top, run_dir, base, pack)
                .iter()
                .any(|c| c == command)
        })
}
