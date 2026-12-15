//! Raw object export, never checkout/archive (which apply attributes or filters).
use super::error;
use crate::PackError;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};

fn git(top: &Path, args: &[&str]) -> Result<Vec<u8>, PackError> {
    let out = adlc_evidence::git_read_command(top)
        .map_err(|e| error(e.message))?
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| error(format!("Cannot run trusted git: {e}.")))?;
    if !out.status.success() {
        return Err(error(
            "Cannot read base-proof objects; fetch the full base and head history, then retry.",
        ));
    }
    Ok(out.stdout)
}
pub(crate) fn resolve(top: &Path, commit: &str) -> Result<String, PackError> {
    let out = git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{commit}}"),
        ],
    )?;
    Ok(String::from_utf8_lossy(&out).trim().into())
}
struct Temp(PathBuf);
fn private_dir(path: &Path) -> Result<(), PackError> {
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder
        .create(path)
        .map_err(|e| error(format!("Cannot create the base-proof folder: {e}.")))
}
impl Temp {
    fn new() -> Result<Self, PackError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // scratch: allow, production code; Drop removes this folder.
        let path = std::env::temp_dir().join(format!(
            "adlc-base-proof-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        private_dir(&path)?;
        let mut temp = Self(path);
        temp.0 = temp.0.canonicalize().map_err(|e| error(e.to_string()))?;
        #[cfg(windows)]
        {
            temp.0 = adlc_evidence::windows_path(&temp.0).into();
        }
        Ok(temp)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{Temp, private_dir};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn private_dir_creates_folder_with_mode_0700() {
        let temp = Temp::new().unwrap();
        let path = temp.0.join("private");
        private_dir(&path).unwrap();
        let metadata = std::fs::metadata(path).unwrap();
        assert!(metadata.is_dir());
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);
    }
}

struct Entry {
    mode: String,
    oid: String,
}
fn entries(view: &Path, commit: &str) -> Result<BTreeMap<String, Entry>, PackError> {
    let bytes = git(view, &["ls-tree", "-r", "-z", commit])?;
    let mut entries = BTreeMap::new();
    for entry in bytes.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let tab = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or_else(|| error("Invalid git tree entry."))?;
        let header =
            std::str::from_utf8(&entry[..tab]).map_err(|_| error("Invalid git tree header."))?;
        let parts: Vec<_> = header.split(' ').collect();
        let path = std::str::from_utf8(&entry[tab + 1..])
            .map_err(|_| error("Rename non-UTF-8 paths before base-proof."))?;
        safe_path(path)?;
        if parts.len() != 3 {
            return Err(error("Invalid git tree header."));
        }
        entries.insert(
            path.into(),
            Entry {
                mode: parts[0].into(),
                oid: parts[2].into(),
            },
        );
    }
    Ok(entries)
}
fn safe_path(path: &str) -> Result<(), PackError> {
    if path.is_empty()
        || path.contains(['\\', ':'])
        || path.split('/').any(|p| {
            ["", ".", ".."].contains(&p)
                || p.eq_ignore_ascii_case(".git")
                || (cfg!(windows)
                    && (p.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git")
                        || p.eq_ignore_ascii_case("git~1")))
        })
    {
        return Err(error(
            "Unsafe path in base-proof tree; rename the path, then retry.",
        ));
    }
    Ok(())
}
#[cfg(all(test, windows))]
#[test]
fn windows_metadata_aliases_are_unsafe() {
    for path in [".git.", ".git ", "GIT~1", "nested/.git./file"] {
        assert!(safe_path(path).is_err(), "{path}");
    }
}
pub(super) fn no_links(top: &Path, path: &str) -> Result<(), PackError> {
    safe_path(path)?;
    crate::test_record::no_symlink(top, path)
}
pub(crate) struct Tree {
    temp: Temp,
    path: PathBuf,
    base: BTreeMap<String, Entry>,
    head: BTreeMap<String, Entry>,
    checkout: PathBuf,
    blobs: BTreeMap<Vec<u8>, Vec<u8>>,
    commit: String,
    object_format: String,
}
impl Tree {
    pub(crate) fn new(
        top: &Path,
        base_commit: &str,
        head: &str,
        tests: &[String],
    ) -> Result<Self, PackError> {
        let temp = Temp::new()?;
        let view = temp.0.join("objects.git");
        let target = view
            .to_str()
            .ok_or_else(|| error("Set TMPDIR to a UTF-8 path, then retry base-proof."))?;
        let format = git(top, &["rev-parse", "--show-object-format"])?;
        let format = String::from_utf8_lossy(&format);
        git(
            top,
            &[
                "init",
                "--bare",
                "--quiet",
                "--template=",
                &format!("--object-format={}", format.trim()),
                target,
            ],
        )?;
        let common = git(
            top,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let common = std::str::from_utf8(&common)
            .map_err(|_| error("Move the clone to a UTF-8 path, then retry."))?
            .trim();
        if common.contains(['\n', '\r']) {
            return Err(error(
                "Move the clone to a path without newlines, then retry.",
            ));
        }
        // Share objects only: no clone config, hooks, attributes, index or refs.
        std::fs::write(
            view.join("objects/info/alternates"),
            format!("{common}/objects\n"),
        )
        .map_err(|e| error(e.to_string()))?;
        let base = entries(&view, base_commit)?;
        let head = entries(&view, head)?;
        let ids: BTreeSet<_> = base
            .values()
            .chain(tests.iter().filter_map(|p| head.get(p)))
            .filter(|entry| entry.mode != "160000")
            .map(|entry| entry.oid.as_bytes().to_vec())
            .collect();
        let objects = ids.iter().map(|id| (id.clone(), id.clone())).collect();
        let blobs = crate::changes::blob_contents(&view, &objects, &ids)?;
        let tree = Self {
            path: temp.0.join("tree"),
            base,
            head,
            temp,
            checkout: top.into(),
            blobs,
            commit: base_commit.into(),
            object_format: format.trim().into(),
        };
        tree.init_tree()?;
        for (path, entry) in &tree.base {
            tree.write(path, entry)?;
        }
        super::deps::copy(&tree.checkout, &tree.path, tree.base.keys())?;
        Ok(tree)
    }
    pub(crate) fn path(&self) -> PathBuf {
        self.path.clone()
    }
    /// A new private folder next to the export, removed with it.
    pub(crate) fn folder(&self, name: &str) -> Result<PathBuf, PackError> {
        let path = self.temp.0.join(name);
        private_dir(&path)?;
        Ok(path)
    }
    fn init_tree(&self) -> Result<(), PackError> {
        private_dir(&self.path)?;
        let path = self
            .path
            .to_str()
            .ok_or_else(|| error("Set TMPDIR to a UTF-8 path, then retry base-proof."))?;
        git(
            &self.checkout,
            &[
                "init",
                "--quiet",
                "--template=",
                &format!("--object-format={}", self.object_format),
                path,
            ],
        )?;
        let objects = self.temp.0.join("objects.git/objects");
        let objects = objects
            .to_str()
            .ok_or_else(|| error("Set TMPDIR to a UTF-8 path, then retry base-proof."))?;
        if objects.contains(['\n', '\r']) {
            return Err(error(
                "Set TMPDIR to a path without newlines, then retry base-proof.",
            ));
        }
        std::fs::write(
            self.path.join(".git/objects/info/alternates"),
            format!("{objects}\n"),
        )
        .map_err(|e| error(e.to_string()))?;
        std::fs::write(self.path.join(".git/HEAD"), format!("{}\n", self.commit))
            .map_err(|e| error(e.to_string()))?;
        // Populate only the index: checkout would apply attributes and filters.
        git(&self.path, &["read-tree", &self.commit])?;
        Ok(())
    }
    /// The reason and next action when a base package has no installed dependencies.
    pub(super) fn missing_dependencies(&self) -> Result<Option<(String, String)>, PackError> {
        super::deps::missing(&self.checkout, self.base.keys())
    }
    /// Only cargo's build cache survives Run A; Run B gets a separate base export
    /// with a fresh copy of the checkout's installed dependencies.
    pub(super) fn fresh(&mut self) -> Result<(), PackError> {
        let previous = self.path();
        let target = self.cargo_target()?;
        self.path = self.temp.0.join("tree-b");
        self.init_tree()?;
        for (path, entry) in &self.base {
            self.write(path, entry)?;
        }
        super::deps::copy(&self.checkout, &self.path, self.base.keys())?;
        let fresh_target = self.cargo_target()?;
        if target.is_dir() && !fresh_target.exists() {
            std::fs::rename(target, fresh_target).map_err(|e| error(e.to_string()))?;
        }
        let _ = std::fs::remove_dir_all(previous);
        Ok(())
    }
    pub(super) fn validate_tests(&self, paths: &[String]) -> Result<(), PackError> {
        for path in paths {
            for (entries, label) in [(&self.base, "base"), (&self.head, "head")] {
                let mut prefix = String::new();
                for part in path.split('/') {
                    if !prefix.is_empty() {
                        prefix.push('/');
                    }
                    prefix.push_str(part);
                    if let Some(entry) = entries.get(&prefix)
                        && entry.mode != "100644"
                        && entry.mode != "100755"
                    {
                        return Err(error(format!(
                            "Test path `{path}` has a symlink or non-regular file in {label}."
                        )));
                    }
                }
            }
            no_links(&self.checkout, path)?;
            no_links(&self.path(), path)?;
            if let Some(entry) = self.head.get(path) {
                let bytes = self.blob(entry)?;
                let checked = std::fs::read(self.checkout.join(path))
                    .map_err(|e| error(format!("Cannot read committed test `{path}`: {e}.")))?;
                if bytes != checked {
                    let (_, autocrlf) =
                        adlc_evidence::GitReader::open_with_checkout(&self.checkout)
                            .map_err(|e| error(e.message))?;
                    if !autocrlf || !adlc_evidence::crlf_checkout(bytes, &checked) {
                        return Err(error(format!(
                            "Test `{path}` differs from its committed content."
                        )));
                    }
                }
            } else if !std::fs::symlink_metadata(self.checkout.join(path))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                return Err(error(format!(
                    "Deleted test `{path}` differs from its committed absence."
                )));
            }
        }
        Ok(())
    }
    fn blob(&self, entry: &Entry) -> Result<&[u8], PackError> {
        self.blobs
            .get(entry.oid.as_bytes())
            .map(Vec::as_slice)
            .ok_or_else(|| error("Missing base-proof blob; fetch the missing objects, then retry."))
    }
    /// A self-editing command cannot change what Run B is proving against.
    pub(super) fn verify_tree(&self, tests: &[String], overlaid: bool) -> Result<(), PackError> {
        let mut expected: BTreeMap<_, _> = self.base.iter().collect();
        if overlaid {
            for path in tests {
                if let Some(entry) = self.head.get(path) {
                    expected.insert(path, entry);
                } else {
                    expected.remove(path);
                    if std::fs::symlink_metadata(self.path().join(path)).is_ok() {
                        return Err(error(format!(
                            "Deleted test `{path}` changed while base-proof ran."
                        )));
                    }
                }
            }
        }
        for (path, entry) in expected {
            let full = self.path().join(path);
            let same = if entry.mode == "160000" {
                std::fs::symlink_metadata(full)
                    .is_ok_and(|meta| meta.is_dir() && !meta.is_symlink())
            } else if entry.mode == "120000" {
                std::fs::read_link(full).is_ok_and(|target| {
                    self.blob(entry)
                        .is_ok_and(|bytes| target.as_os_str().as_encoded_bytes() == bytes)
                })
            } else {
                no_links(&self.path(), path)?;
                std::fs::read(full)
                    .is_ok_and(|bytes| self.blob(entry).is_ok_and(|expected| bytes == expected))
            };
            if !same {
                return Err(error(format!(
                    "Base file `{path}` changed while base-proof ran."
                )));
            }
        }
        Ok(())
    }
    pub(super) fn cargo_target(&self) -> Result<PathBuf, PackError> {
        let path = self.path().join("target");
        no_links(&self.path(), "target")?;
        Ok(path)
    }
    fn write(&self, path: &str, entry: &Entry) -> Result<(), PackError> {
        no_links(&self.path(), path)?;
        let full = self.path().join(path);
        std::fs::create_dir_all(full.parent().expect("relative file parent"))
            .map_err(|e| error(e.to_string()))?;
        if entry.mode == "160000" {
            return std::fs::create_dir_all(full).map_err(|e| error(e.to_string()));
        }
        let bytes = self.blob(entry)?;
        if entry.mode == "120000" {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                return std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(bytes), full)
                    .map_err(|e| error(e.to_string()));
            }
            #[cfg(not(unix))]
            {
                return Err(error(
                    "The base contains a symlink; remove it or run base-proof on a host that supports symlinks.",
                ));
            }
        }
        if entry.mode != "100644" && entry.mode != "100755" {
            return Err(error("Unsupported base tree mode."));
        }
        std::fs::write(&full, bytes).map_err(|e| error(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                full,
                std::fs::Permissions::from_mode(if entry.mode == "100755" { 0o755 } else { 0o644 }),
            )
            .map_err(|e| error(e.to_string()))?;
        }
        Ok(())
    }
    pub(super) fn overlay(&self, paths: &[String]) -> Result<(), PackError> {
        self.validate_tests(paths)?;
        for path in paths {
            if let Some(entry) = self.head.get(path) {
                self.write(path, entry)?;
                git(
                    &self.path,
                    &[
                        "update-index",
                        "--add",
                        "--cacheinfo",
                        &entry.mode,
                        &entry.oid,
                        path,
                    ],
                )?;
            } else {
                git(&self.path, &["update-index", "--force-remove", "--", path])?;
                match std::fs::remove_file(self.path().join(path)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(error(format!("Cannot overlay deleted test `{path}`: {e}.")));
                    }
                }
            }
        }
        Ok(())
    }
}
