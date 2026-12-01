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

pub(crate) fn tests(
    ctx: &Ctx,
    packs: &[Pack],
    snapshot: &Value,
    previous: Option<&Map<String, Value>>,
) -> Result<(Map<String, Value>, bool), String> {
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
        if Instant::now() >= ctx.deadline {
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
    let eligible = previous.is_some_and(|old| {
        tests.len() > old.len()
            && old
                .iter()
                .all(|(path, record)| tests.get(path) == Some(record))
            && safe_additions(
                packs,
                &paths,
                tests
                    .keys()
                    .map(String::as_str)
                    .filter(|path| !old.contains_key(*path)),
            )
    });
    Ok((tests, eligible))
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
