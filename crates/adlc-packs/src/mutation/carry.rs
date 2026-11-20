use super::*;
use serde_json::Map;
use std::io::Write;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
    format!("{:x}", hash.finalize())
}

fn archive(dir: &Path, sha: &str, bytes: &[u8]) -> Option<()> {
    let path = dir.join(sha);
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
        return Some(());
    }
    let tmp = dir.join(format!("{sha}.{}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).ok()?;
    let wrote = file.write_all(bytes);
    drop(file);
    let saved = wrote.and_then(|()| fs::rename(&tmp, &path));
    if saved.is_err() {
        let _ = fs::remove_file(tmp);
    }
    saved.ok()
}

fn appended_without_markers(
    dir: &Path,
    old: &Value,
    new: &[u8],
    packs: &[Pack],
    path: &str,
) -> bool {
    let Some(sha) = old["sha256"]
        .as_str()
        .filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return false;
    };
    let saved = dir.join(sha);
    let Some(old) = fs::symlink_metadata(&saved)
        .ok()
        .filter(|m| m.is_file())
        .and_then(|_| fs::read(saved).ok())
        .filter(|bytes| digest(bytes) == sha)
        .filter(|bytes| !bytes.contains(&0))
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return false;
    };
    let Ok(mut appended) = std::str::from_utf8(new) else {
        return false;
    };
    if new.contains(&0) {
        return false;
    }
    let mut lines: Vec<_> = old.split('\n').collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    for line in lines {
        let (next, rest) = appended.split_once('\n').unwrap_or((appended, ""));
        if next != line {
            return false;
        }
        appended = rest;
    }
    !packs
        .iter()
        .any(|pack| pack.is_test(path) && pack.has_test_focus_skip_marker(appended))
}

pub(super) fn tests(
    ctx: &Ctx,
    state: &Path,
    packs: &[Pack],
    previous: Option<&Map<String, Value>>,
) -> Option<(Map<String, Value>, bool)> {
    let paths = changes::visible_paths(ctx.top).ok()?;
    let root = ctx.top.canonicalize().ok()?;
    let dir = state.join("test-snapshots");
    fs::create_dir_all(&dir).ok()?;
    if fs::symlink_metadata(&dir).ok()?.file_type().is_symlink() {
        return None;
    }
    let mut tests = Map::new();
    let mut eligible = previous.is_some();
    for path in paths.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        if Instant::now() >= ctx.deadline {
            return None;
        }
        let path = std::str::from_utf8(path).ok()?;
        if !is_test(packs, path) || tests.contains_key(path) {
            continue;
        }
        let file = root.join(path);
        if !file
            .parent()?
            .canonicalize()
            .is_ok_and(|parent| parent.starts_with(&root))
        {
            // A deleted directory simply makes its tracked tests absent.
            if file.parent()?.exists() {
                return None;
            }
            continue;
        }
        let (kind, bytes) = match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() => ("file", fs::read(&file).ok()?),
            Ok(meta) if meta.is_symlink() => (
                "symlink",
                fs::read_link(&file)
                    .ok()?
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec(),
            ),
            Ok(_) => return None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let sha = digest(&bytes);
        let record = json!({"kind":kind,"sha256":sha});
        if let Some(old) = previous.and_then(|old| old.get(path))
            && *old != record
        {
            eligible &= kind == "file"
                && old["kind"] == "file"
                && appended_without_markers(&dir, old, &bytes, packs, path);
        }
        if kind == "file" {
            archive(&dir, &sha, &bytes)?;
        }
        tests.insert(path.into(), record);
    }
    // With the other inputs unchanged, a legitimate key change must come
    // from a changed test snapshot. Do not trust an isolated stale key.
    eligible &= previous
        .is_some_and(|old| *old != tests && old.keys().all(|path| tests.contains_key(path)));
    Some((tests, eligible))
}
