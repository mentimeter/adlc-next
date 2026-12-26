use super::*;
use serde_json::Map;
use std::collections::BTreeSet;

fn digest(bytes: &[u8]) -> String {
    adlc_evidence::lower_hex(&Sha256::digest(bytes))
}

pub(super) fn code_hash(top: &Path, base: &str, snapshot: &Value, packs: &[Pack]) -> String {
    let mut hash = Sha256::new();
    hash.update(base.as_bytes());
    for entry in snapshot["files"].as_array().expect("snapshot files") {
        let file = entry["path"].as_str().expect("snapshot path");
        if !is_test(packs, file) {
            hash.update(entry.to_string());
            // A changed executable bit can change runner behavior even when
            // the bytes of a previously changed file still match.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::symlink_metadata(top.join(file))
                    .map_or(0, |meta| meta.permissions().mode());
                hash.update(mode.to_le_bytes());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = top;
    adlc_evidence::lower_hex(&hash.finalize())
}

/// The earlier test files that changed since the saved snapshot.
pub(crate) type Edited = BTreeSet<String>;

/// The test snapshot of this call, and the earlier test files that changed since the saved
/// one when earlier kills may carry over: `None` when no kill carries (contract, "Mutation:
/// carry-over").
pub(crate) fn tests(
    ctx: &Ctx,
    packs: &[Pack],
    snapshot: &Value,
    previous: Option<&Map<String, Value>>,
) -> Result<(Map<String, Value>, Option<Edited>), String> {
    let listed = changes::visible_paths(ctx.top).map_err(|e| e.message)?;
    let listed =
        std::str::from_utf8(&listed).map_err(|_| "A Git-visible path is not UTF-8.".to_owned())?;
    let mut paths: BTreeSet<_> = listed.split('\0').filter(|path| !path.is_empty()).collect();
    paths.extend(
        snapshot["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| !file["sha256"].is_null())
            .filter_map(|file| file["path"].as_str()),
    );
    let root = ctx.top.canonicalize().map_err(|e| e.to_string())?;
    let mut tests = Map::new();
    for &path in &paths {
        if adlc_base::clock::now() >= ctx.deadline {
            return Err("The deadline expired while checking the test snapshot.".into());
        }
        if !is_test(packs, path) {
            continue;
        }
        let file = root.join(path);
        let unreadable = |e| format!("Cannot read test path `{path}`: {e}.");
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(format!("Test path `{path}` is not a regular file.")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(e)),
        }
        let resolved = file.canonicalize().map_err(unreadable)?;
        if !resolved.starts_with(&root) {
            return Err(format!(
                "Test path `{path}` resolves outside the repository."
            ));
        }
        let sha = digest(&fs::read(resolved).map_err(unreadable)?);
        tests.insert(path.into(), json!({"kind":"file","sha256":sha}));
    }
    // Every earlier test file still exists. Each added file is safe, and at least one test
    // file was added or edited.
    let carry = previous.and_then(|old| {
        let edited = old
            .iter()
            .filter(|(path, record)| tests.get(*path).is_some_and(|now| now != *record))
            .map(|(path, _)| path.clone())
            .collect::<BTreeSet<_>>();
        let added = tests
            .keys()
            .map(String::as_str)
            .filter(|path| !old.contains_key(*path))
            .collect::<Vec<_>>();
        (old.keys().all(|path| tests.contains_key(path))
            && (!added.is_empty() || !edited.is_empty())
            && edited.iter().all(|path| named_like_a_test(packs, path))
            && safe_additions(packs, &paths, added.into_iter()))
        .then_some(edited)
    });
    Ok((tests, carry))
}

/// True when an earlier kill carries over. With no edited test file, every kill does. Text
/// added to a test file can disable the test that made a kill, so after an edit only a kill
/// whose killing file is known and unedited carries. Any other kill is rechecked or runs in
/// full. A kill that records a killing file carries only when that file still reaches the
/// same content as when the kill was recorded (contract, "Mutation: carry-over").
pub(crate) fn carries(top: &Path, old: &Value, edited: &BTreeSet<String>) -> bool {
    if old["outcome"] != "killed" {
        return false;
    }
    let Some(file) = old["killingFile"]["file"].as_str() else {
        return edited.is_empty();
    };
    !edited.contains(file)
        && serde_json::from_value::<adlc_mutator::FileIdentity>(old["killingFileIdentity"].clone())
            .is_ok_and(|saved| identity(top, file).is_some_and(|now| now == saved))
}

/// What the test file `file` reaches now: the resolved file after every symbolic link, its
/// content digest, and on Unix its device and inode. `None` when it cannot be read.
pub(crate) fn identity(top: &Path, file: &str) -> Option<adlc_mutator::FileIdentity> {
    let root = top.canonicalize().ok()?;
    let resolved = root.join(file).canonicalize().ok()?;
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = fs::read(&resolved).ok()?;
    let target = resolved.strip_prefix(&root).unwrap_or(&resolved);
    #[cfg(unix)]
    let (device, inode) = {
        use std::os::unix::fs::MetadataExt;
        (Some(meta.dev()), Some(meta.ino()))
    };
    #[cfg(not(unix))]
    let (device, inode) = (None, None);
    Some(adlc_mutator::FileIdentity {
        target: target.to_string_lossy().replace('\\', "/"),
        sha256: digest(&bytes),
        device,
        inode,
    })
}

/// Records the identity of the killing file of each kill that has none yet. The run loop
/// clears it whenever a mutant gets a new killing file.
pub(crate) fn record_identities(top: &Path, mutants: &mut [adlc_mutator::Mutant]) {
    for mutant in mutants {
        if mutant.outcome == "killed" && mutant.killing_file_identity.is_none() {
            mutant.killing_file_identity = mutant
                .killing_file
                .as_ref()
                .and_then(|file| identity(top, &file.file));
        }
    }
}

/// True when an edited test file is named like a test of its pack, by the pack's
/// `mutation.addedTestNames`. Any other file that the test globs match, such as a helper that
/// test files import, can change a test of another file. A pack without those names has no
/// such proof.
fn named_like_a_test(packs: &[Pack], path: &str) -> bool {
    let name = path.split('/').next_back().unwrap_or(path);
    test_pack(packs, path)
        .and_then(|pack| pack.mutation.added_test_names.as_ref())
        .is_some_and(|patterns| adlc_paths::glob::any_match(patterns, name))
}

fn safe_additions<'a>(
    packs: &[Pack],
    paths: &BTreeSet<&str>,
    added: impl Iterator<Item = &'a str>,
) -> bool {
    // Default macOS and Windows file systems ignore case when a runner resolves a path.
    let stem = |path: &str| {
        Path::new(&path.to_ascii_lowercase())
            .with_extension("")
            .to_string_lossy()
            .into_owned()
    };
    let mut stems = BTreeMap::new();
    for path in added {
        let mut parts = path.split('/');
        let name = parts.next_back().expect("a path has a name");
        let pack = test_pack(packs, path);
        let forbidden = pack.map_or(&[][..], |pack| &pack.mutation.added_test_forbidden_dirs[..]);
        if parts.any(|component| forbidden.iter().any(|dir| dir == component)) {
            return false;
        }
        if pack
            .and_then(|pack| pack.mutation.added_test_names.as_ref())
            .is_some_and(|patterns| !adlc_paths::glob::any_match(patterns, name))
        {
            return false;
        }
        if stems.insert(stem(path), path).is_some() {
            return false;
        }
    }
    // Include non-test and unchanged tracked paths: module resolution can
    // choose the added test where a runner used to load one of those files.
    paths
        .iter()
        .all(|path| stems.get(&stem(path)).is_none_or(|added| added == path))
}
