//! Raw object export, never checkout/archive (which apply attributes or filters).
use super::error;
use crate::{PackError, kept_folder, manifest};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};

fn git<S: AsRef<OsStr>>(top: &Path, args: &[S]) -> Result<Vec<u8>, PackError> {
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
/// The id of the tree of `commit`.
pub(crate) fn tree_of(top: &Path, commit: &str) -> Result<String, PackError> {
    let out = git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{tree}}"),
        ],
    )?;
    Ok(String::from_utf8_lossy(&out).trim().into())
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
pub(crate) struct Temp(pub(crate) PathBuf);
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
fn private_dirs(path: &Path) -> Result<(), PackError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|e| error(format!("Cannot create the base-proof folder: {e}.")))
}
/// Removes `path` without following a link at it. A missing path is already gone.
fn remove_path(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            std::fs::remove_dir_all(path)
        }
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
/// Makes sure `path` is a real folder, never a link. A link or file at it is removed first.
fn ensure_private_dir(path: &Path) -> Result<(), PackError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => {
            remove_path(path)
                .map_err(|e| error(format!("Cannot replace the base-proof folder: {e}.")))?;
            private_dirs(path)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => private_dirs(path),
        Err(e) => Err(error(format!("Cannot inspect the base-proof folder: {e}."))),
    }
}
/// Removes a link or a file at the build folder of a pack, so that the tool creates a real
/// folder there. A real folder stays, with what an earlier command kept in it.
fn clear_unsafe_build_dir(path: &Path) -> Result<(), PackError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => remove_path(path)
            .map_err(|e| error(format!("Cannot replace the base-proof build folder: {e}."))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(error(format!(
            "Cannot inspect the base-proof build folder: {e}."
        ))),
    }
}
/// Makes folders that a command left without write permission removable, without following links.
#[cfg(unix)]
fn make_removable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                make_removable(&entry.path());
            }
        }
    }
}
#[cfg(not(unix))]
fn make_removable(_path: &Path) {}
impl Temp {
    pub(crate) fn new() -> Result<Self, PackError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // scratch: allow, production code; Drop removes this folder.
        let path = std::env::temp_dir().join(format!(
            "adlc-base-proof-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            adlc_base::clock::system_now()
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
    use super::{Temp, Tree, file_matches, private_dir, stamp};
    use crate::kept_folder;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    struct Repo {
        _scratch: adlc_conformance::fixture::Scratch,
        root: PathBuf,
        top: PathBuf,
        base: String,
        head: String,
    }
    impl Repo {
        fn new(label: &str) -> Self {
            let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let scratch =
                adlc_conformance::fixture::Scratch::new(&base.join("target/tmp"), label).unwrap();
            let top = scratch.path.join("repo");
            std::fs::create_dir_all(&top).unwrap();
            adlc_conformance::test_env::init_repo(&top);
            for (path, text) in [
                ("package.json", "{}\n"),
                ("packages/a/package.json", "{}\n"),
                ("packages/a/index.js", "export {};\n"),
            ] {
                let path = top.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let git = |args: &[&str]| adlc_conformance::test_env::git_in(&top, args).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "--quiet", "-m", "base"]);
            let base = git(&["rev-parse", "HEAD"]).trim().to_owned();
            std::fs::write(top.join("packages/a/index.js"), "export const x = 1;\n").unwrap();
            git(&["add", "-A"]);
            git(&["commit", "--quiet", "-m", "head"]);
            let head = git(&["rev-parse", "HEAD"]).trim().to_owned();
            let root = kept_folder::root_for(&top);
            Self {
                _scratch: scratch,
                root,
                top,
                base,
                head,
            }
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A Cargo build that sets `CARGO_TARGET_DIR` from the export's environment creates the
    /// target folder itself, so Cargo leaves its `CACHEDIR.TAG` there.
    #[test]
    fn a_cargo_build_in_the_base_export_leaves_its_cache_tag() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let repo = Repo::new("tree-cargo-tag");
        let tree = Tree::new(&repo.top, &repo.base, &repo.head, &[]).unwrap();
        let (_, target) = tree
            .copy_env()
            .into_iter()
            .find(|(name, _)| name == "CARGO_TARGET_DIR")
            .unwrap();
        let krate = repo.root.join("crate");
        std::fs::create_dir_all(krate.join("src")).unwrap();
        std::fs::write(
            krate.join("Cargo.toml"),
            "[package]\nname = \"synthetic\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(krate.join("src/lib.rs"), "").unwrap();
        let built = std::process::Command::new("cargo")
            .args(["build", "--offline", "--quiet"])
            .current_dir(&krate)
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap();
        assert!(built.success());
        let tag = std::fs::read_to_string(Path::new(&target).join("CACHEDIR.TAG")).unwrap();
        assert!(tag.contains("cargo"), "{tag}");
    }

    #[test]
    fn kept_base_export_reuses_its_path_build_and_caches() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let repo = Repo::new("tree-kept");
        let fixed = repo.root.join("base/tree");
        let build = repo.root.join("base/build/rust");
        let tree = Tree::new(&repo.top, &repo.base, &repo.head, &[]).unwrap();
        assert_eq!(tree.path(), fixed);
        assert_eq!(
            tree.copy_env(),
            vec![(
                "CARGO_TARGET_DIR".to_owned(),
                build.as_os_str().to_os_string()
            )]
        );
        assert!(
            !build.exists() && build.parent().unwrap().is_dir(),
            "ADLC creates only the private parent of the build folder"
        );
        std::fs::create_dir_all(&build).unwrap();
        let marker = build.join("marker");
        std::fs::write(&marker, "kept").unwrap();
        drop(tree);

        let mut tree = Tree::new(&repo.top, &repo.base, &repo.head, &[]).unwrap();
        assert_eq!(tree.path(), fixed, "a new export uses the fixed path");
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            "kept",
            "a new export keeps the build folder"
        );
        let packs = crate::manifest::builtin().unwrap();
        let pack = packs
            .iter()
            .find(|pack| pack.copies.keep.len() >= 2)
            .unwrap();
        let cache_a = pack.copies.keep[0].dir.clone();
        let cache_b = pack.copies.keep[1].dir.clone();
        let top_cache = format!("{cache_a}/cached.txt");
        let nested_cache = format!("packages/a/{cache_b}/nested.txt");
        for (path, text) in [(&top_cache, "warm"), (&nested_cache, "nested")] {
            let file = tree.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
        }
        tree.stash_caches();
        assert!(!tree.path().join(&cache_a).exists());
        assert!(!tree.path().join(format!("packages/a/{cache_b}")).exists());
        let kept_a = format!("base/caches/{}/{cache_a}/cached.txt", pack.id);
        let kept_b = format!("base/caches/{}/packages/a/{cache_b}/nested.txt", pack.id);
        for (path, text) in [(&kept_a, "warm"), (&kept_b, "nested")] {
            assert_eq!(
                std::fs::read_to_string(repo.root.join(path)).unwrap(),
                text,
                "{path}"
            );
        }
        tree.fresh().unwrap();
        assert_eq!(tree.path(), fixed, "a fresh export keeps the path");
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            "kept",
            "a fresh export keeps the build folder"
        );
        assert_eq!(
            std::fs::read_to_string(tree.path().join(&top_cache)).unwrap(),
            "warm",
            "a fresh export restores the kept cache"
        );
        assert_eq!(
            std::fs::read_to_string(tree.path().join(&nested_cache)).unwrap(),
            "nested"
        );
        let from_b = format!("{cache_a}/from-b.txt");
        std::fs::write(tree.path().join(&from_b), "b").unwrap();
        drop(tree);

        let tree = Tree::new(&repo.top, &repo.base, &repo.head, &[]).unwrap();
        assert_eq!(
            std::fs::read_to_string(tree.path().join(&from_b)).unwrap(),
            "b",
            "a new export restores the cache left in the export"
        );
        drop(tree);

        let held = kept_folder::acquire(&repo.top).unwrap();
        let fallback = Tree::new(&repo.top, &repo.base, &repo.head, &[]).unwrap();
        assert_ne!(fallback.path(), fixed, "a busy lock uses a cold path");
        let ephemeral = fallback.path().parent().unwrap().to_path_buf();
        drop(fallback);
        assert!(
            !ephemeral.exists(),
            "the cold export is removed when it drops"
        );
        drop(held);
    }

    #[test]
    fn private_dir_creates_folder_with_mode_0700() {
        let temp = Temp::new().unwrap();
        let path = temp.0.join("private");
        private_dir(&path).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        assert!(metadata.is_dir());
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);
        let file = path.join("file");
        std::fs::write(&file, b"same").unwrap();
        let stored = stamp(&file);
        assert!(file_matches(stored, &file, b"same"));
        std::fs::write(&file, b"same").unwrap();
        assert!(file_matches(stored, &file, b"same"));
        std::fs::write(&file, b"diff").unwrap();
        assert!(!file_matches(stored, &file, b"same"));
        std::fs::write(&file, b"other").unwrap();
        assert!(!file_matches(stored, &file, b"same"));
        std::fs::remove_file(&file).unwrap();
        assert!(!file_matches(stored, &file, b"same"));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    len: u64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

/// Cheap change stamp of `path`. A changed stamp falls back to comparing the bytes.
fn stamp(path: &Path) -> Option<Stamp> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).ok()?;
        Some(Stamp {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether `path` still holds `expected`. An equal stamp proves it without reading the file;
/// any other case compares the bytes.
fn file_matches(stored: Option<Stamp>, path: &Path, expected: &[u8]) -> bool {
    if let Some(stored) = stored
        && stamp(path) == Some(stored)
    {
        return true;
    }
    std::fs::read(path).is_ok_and(|bytes| bytes == expected)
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
// The rules of git check-ref-format, applied in-process to avoid a git start per ref.
fn valid_ref(name: &[u8]) -> bool {
    name.starts_with(b"refs/")
        && !name.ends_with(b".")
        && !name.windows(2).any(|pair| pair == b".." || pair == b"@{")
        && !name
            .iter()
            .any(|b| b.is_ascii_control() || b" ~^:?*[\\".contains(b))
        && name
            .split(|b| *b == b'/')
            .all(|part| !part.is_empty() && !part.starts_with(b".") && !part.ends_with(b".lock"))
}

fn ref_path(name: &[u8]) -> Result<OsString, PackError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(name.into()))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(name)
            .map(OsString::from)
            .map_err(|_| error("Rename non-UTF-8 remote refs, then retry base-proof."))
    }
}

struct RemoteRefs {
    packed: Vec<u8>,
    symbolic: Vec<(OsString, OsString)>,
    expected: Vec<u8>,
}
impl RemoteRefs {
    fn read(top: &Path, object_format: &str) -> Result<Self, PackError> {
        let out = git(
            top,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(symref)",
                "refs/remotes/",
            ],
        )?;
        let invalid = || error("Invalid remote ref; repair the ref, then retry base-proof.");
        let mut refs = Self {
            packed: Vec::new(),
            symbolic: Vec::new(),
            expected: Vec::new(),
        };
        for line in out.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
            let mut fields = line.split(|b| *b == 0);
            let (Some(name), Some(oid), Some(target), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(invalid());
            };
            let oid_len = if object_format == "sha256" { 64 } else { 40 };
            if !name.starts_with(b"refs/remotes/")
                || !valid_ref(name)
                || oid.len() != oid_len
                || !oid.iter().all(u8::is_ascii_hexdigit)
            {
                return Err(invalid());
            }
            refs.expected.extend_from_slice(name);
            refs.expected.push(0);
            refs.expected.extend_from_slice(oid);
            refs.expected.push(0);
            if !target.is_empty() {
                let path = ref_path(name)?;
                // for-each-ref reports the final target; keep each link in a chain.
                let immediate = git(
                    top,
                    &[
                        OsStr::new("symbolic-ref"),
                        OsStr::new("--no-recurse"),
                        path.as_os_str(),
                    ],
                )
                .map_err(|_| {
                    error(
                        "Cannot read a symbolic remote ref; check the refs, then retry base-proof.",
                    )
                })?;
                let immediate = immediate.strip_suffix(b"\n").ok_or_else(invalid)?;
                if immediate.starts_with(b"refs/remotes/") {
                    if !valid_ref(immediate) {
                        return Err(invalid());
                    }
                    refs.symbolic.push((path, ref_path(immediate)?));
                    refs.expected.extend_from_slice(b"1\n");
                    continue;
                }
            }
            // A target outside the remote namespace is not copied. Retain the ID instead.
            refs.expected.extend_from_slice(b"0\n");
            refs.packed.extend_from_slice(oid);
            refs.packed.push(b' ');
            refs.packed.extend_from_slice(name);
            refs.packed.push(b'\n');
        }
        Ok(refs)
    }
    fn write(&self, tree: &Path) -> Result<(), PackError> {
        std::fs::write(tree.join(".git/packed-refs"), &self.packed).map_err(|e| {
            error(format!(
                "Cannot copy remote refs into base-proof: {e}. Check the export folder, then retry."
            ))
        })?;
        for (name, target) in &self.symbolic {
            git(
                tree,
                &[
                    OsStr::new("symbolic-ref"),
                    name.as_os_str(),
                    target.as_os_str(),
                ],
            )
            .map_err(|_| error("Cannot copy a symbolic remote ref; check the refs and export folder, then retry base-proof."))?;
        }
        let inconsistent = || {
            error("Cannot copy remote refs consistently; check the refs, then retry base-proof.")
        };
        for (name, target) in &self.symbolic {
            let actual = git(
                tree,
                &[
                    OsStr::new("symbolic-ref"),
                    OsStr::new("--no-recurse"),
                    name.as_os_str(),
                ],
            )
            .map_err(|_| inconsistent())?;
            if actual.strip_suffix(b"\n") != Some(target.as_encoded_bytes()) {
                return Err(inconsistent());
            }
        }
        let listed = git(
            tree,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(symref)",
                "refs/remotes/",
            ],
        )?;
        let mut actual = Vec::new();
        for line in listed
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
        {
            let mut fields = line.split(|b| *b == 0);
            let (Some(name), Some(oid), Some(target), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(inconsistent());
            };
            actual.extend_from_slice(name);
            actual.push(0);
            actual.extend_from_slice(oid);
            actual.push(0);
            actual.extend_from_slice(if target.is_empty() { b"0\n" } else { b"1\n" });
        }
        if actual != self.expected {
            return Err(inconsistent());
        }
        Ok(())
    }
}

struct KeepCache {
    pack: String,
    /// The cache folder relative to the export, with `/` as its separator.
    rel: String,
}
/// One folder in the export that a build keeps, and its same relative place in the kept caches.
fn keep_caches(packs: &[manifest::Pack], base: &BTreeMap<String, Entry>) -> Vec<KeepCache> {
    let tracked = |path: &str| {
        if base.contains_key(path) {
            return true;
        }
        let prefix = format!("{path}/");
        base.range(prefix.clone()..)
            .next()
            .is_some_and(|(key, _)| key.starts_with(&prefix))
    };
    let mut caches = Vec::new();
    for pack in packs {
        for keep in &pack.copies.keep {
            let mut package_dirs = BTreeSet::new();
            package_dirs.insert(String::new());
            for path in base.keys() {
                let (parent, name) = path
                    .rsplit_once('/')
                    .map_or(("", path.as_str()), |(parent, name)| (parent, name));
                if keep.next_to.iter().any(|next| next == name) {
                    package_dirs.insert(parent.to_owned());
                }
            }
            for dir in package_dirs {
                let rel = if dir.is_empty() {
                    keep.dir.clone()
                } else {
                    format!("{dir}/{}", keep.dir)
                };
                if tracked(&rel)
                    || caches
                        .iter()
                        .any(|cache: &KeepCache| cache.pack == pack.id && cache.rel == rel)
                {
                    continue;
                }
                caches.push(KeepCache {
                    pack: pack.id.clone(),
                    rel,
                });
            }
        }
    }
    caches
}
fn copy_env_for(work: &Path, path: &Path) -> Result<Vec<(String, OsString)>, PackError> {
    let mut vars = Vec::new();
    let dir = path
        .to_str()
        .ok_or_else(|| error("Set TMPDIR to a UTF-8 path, then retry base-proof."))?;
    for pack in manifest::builtin()? {
        if pack.copies.env.is_empty() {
            continue;
        }
        let build_dir = work.join("build").join(&pack.id);
        if pack
            .copies
            .env
            .iter()
            .any(|entry| entry.value.contains("{build}"))
        {
            // ADLC creates only the private parent. Each tool creates its own build folder,
            // so a tool that marks the folders it creates, such as Cargo with `CACHEDIR.TAG`,
            // marks this one.
            ensure_private_dir(&work.join("build"))?;
            clear_unsafe_build_dir(&build_dir)?;
        }
        let build = build_dir
            .to_str()
            .ok_or_else(|| error("Set TMPDIR to a UTF-8 path, then retry base-proof."))?;
        for entry in &pack.copies.env {
            let value = entry.value.replace("{build}", build).replace("{dir}", dir);
            vars.push((entry.name.clone(), OsString::from(value)));
        }
    }
    Ok(vars)
}

pub(crate) struct Tree {
    view: Temp,
    path: PathBuf,
    work: PathBuf,
    #[allow(dead_code)]
    lease: Option<kept_folder::Lease>,
    copy_env: Vec<(String, OsString)>,
    caches: Vec<KeepCache>,
    /// True while the kept caches are in the export (restored and not stashed).
    restored: std::sync::Mutex<bool>,
    base: BTreeMap<String, Entry>,
    head: BTreeMap<String, Entry>,
    checkout: PathBuf,
    blobs: BTreeMap<Vec<u8>, Vec<u8>>,
    commit: String,
    object_format: String,
    remote_refs: RemoteRefs,
    stamps: std::sync::Mutex<BTreeMap<String, Stamp>>,
}
impl Tree {
    pub(crate) fn new(
        top: &Path,
        base_commit: &str,
        head: &str,
        tests: &[String],
    ) -> Result<Self, PackError> {
        let view = Temp::new()?;
        let (lease, work, path) = match kept_folder::acquire(top) {
            Some(lease) => {
                let work = lease.root.join("base");
                ensure_private_dir(&work)?;
                let path = work.join("tree");
                (Some(lease), work, path)
            }
            None => {
                let work = view.0.join("work");
                let path = view.0.join("tree");
                (None, work, path)
            }
        };
        ensure_private_dir(&work)?;
        let objects_git = view.0.join("objects.git");
        let target = objects_git
            .to_str()
            .ok_or_else(|| error("Set TMPDIR to a UTF-8 path, then retry base-proof."))?;
        let format = git(top, &["rev-parse", "--show-object-format"])?;
        let format = String::from_utf8_lossy(&format);
        git(
            top,
            &[
                "-c",
                "init.defaultRefFormat=files",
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
            objects_git.join("objects/info/alternates"),
            format!("{common}/objects\n"),
        )
        .map_err(|e| error(e.to_string()))?;
        let base = entries(&objects_git, base_commit)?;
        let head = entries(&objects_git, head)?;
        let ids: BTreeSet<_> = base
            .values()
            .chain(tests.iter().filter_map(|p| head.get(p)))
            .filter(|entry| entry.mode != "160000")
            .map(|entry| entry.oid.as_bytes().to_vec())
            .collect();
        let objects = ids.iter().map(|id| (id.clone(), id.clone())).collect();
        let blobs = crate::changes::blob_contents(&objects_git, &objects, &ids)?;
        let remote_refs = RemoteRefs::read(top, format.trim())?;
        let copy_env = copy_env_for(&work, &path)?;
        let caches = keep_caches(manifest::builtin()?, &base);
        let tree = Self {
            view,
            path,
            work,
            lease,
            copy_env,
            caches,
            restored: std::sync::Mutex::new(false),
            base,
            head,
            checkout: top.into(),
            blobs,
            commit: base_commit.into(),
            object_format: format.trim().into(),
            remote_refs,
            stamps: std::sync::Mutex::new(BTreeMap::new()),
        };
        tree.clear_export()?;
        tree.init_tree()?;
        for (path, entry) in &tree.base {
            tree.write(path, entry)?;
        }
        super::deps::copy(&tree.checkout, &tree.path, tree.base.keys())?;
        tree.restore_caches();
        Ok(tree)
    }
    /// Whether the exported commit has `path`.
    pub(crate) fn has_base(&self, path: &str) -> bool {
        self.base.contains_key(path)
    }
    /// The repository paths of the exported commit.
    pub(crate) fn base_files(&self) -> BTreeSet<String> {
        self.base.keys().cloned().collect()
    }
    pub(crate) fn path(&self) -> PathBuf {
        self.path.clone()
    }
    /// A new private folder in the ephemeral view folder, removed with it.
    pub(crate) fn folder(&self, name: &str) -> Result<PathBuf, PackError> {
        let path = self.view.0.join(name);
        private_dir(&path)?;
        Ok(path)
    }
    /// Removes the old export at the fixed path, without following links. A folder that a
    /// command left without write permission is made removable first; one that still cannot
    /// be removed is moved aside so the new export can take its place.
    fn clear_export(&self) -> Result<(), PackError> {
        match remove_path(&self.path) {
            Ok(()) => return Ok(()),
            Err(_) => {
                make_removable(&self.path);
                if remove_path(&self.path).is_ok() {
                    return Ok(());
                }
            }
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let aside = self.work.join(format!(
            "tree-old-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            adlc_base::clock::system_now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::rename(&self.path, &aside)
            .map_err(|e| error(format!("Cannot replace the base-proof export folder: {e}.")))?;
        let _ = remove_path(&aside);
        Ok(())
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
                "-c",
                "init.defaultRefFormat=files",
                "init",
                "--quiet",
                "--template=",
                &format!("--object-format={}", self.object_format),
                path,
            ],
        )?;
        let objects = self.view.0.join("objects.git/objects");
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
        self.remote_refs.write(&self.path)?;
        // Populate only the index: checkout would apply attributes and filters.
        git(&self.path, &["read-tree", &self.commit])?;
        Ok(())
    }
    /// The reason and next action when a base package has no installed dependencies.
    pub(super) fn missing_dependencies(
        &self,
        command: &str,
        output: &str,
    ) -> Result<Option<(String, String)>, PackError> {
        super::deps::missing(&self.checkout, self.base.keys(), command, output)
    }
    /// Rebuilds the export at the same path for Run B. Its build and cache folders live
    /// outside the export, so they survive the rebuild.
    pub(super) fn fresh(&mut self) -> Result<(), PackError> {
        self.stash_caches();
        if let Ok(mut stamps) = self.stamps.lock() {
            stamps.clear();
        }
        self.clear_export()?;
        self.init_tree()?;
        for (path, entry) in &self.base {
            self.write(path, entry)?;
        }
        super::deps::copy(&self.checkout, &self.path, self.base.keys())?;
        self.restore_caches();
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
    pub(crate) fn verify_tree(&self, tests: &[String], overlaid: bool) -> Result<(), PackError> {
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
                let stored = self
                    .stamps
                    .lock()
                    .ok()
                    .and_then(|stamps| stamps.get(path).copied());
                self.blob(entry)
                    .is_ok_and(|expected| file_matches(stored, &full, expected))
            };
            if !same {
                return Err(error(format!(
                    "Base file `{path}` changed while base-proof ran."
                )));
            }
        }
        Ok(())
    }
    /// The environment variables that each built-in pack gives its build folder.
    pub(super) fn copy_env(&self) -> Vec<(String, OsString)> {
        self.copy_env.clone()
    }
    fn export_cache(&self, cache: &KeepCache) -> PathBuf {
        let rel: PathBuf = cache.rel.split('/').collect();
        self.path.join(rel)
    }
    fn kept_cache(&self, cache: &KeepCache) -> PathBuf {
        let rel: PathBuf = cache.rel.split('/').collect();
        self.work.join("caches").join(&cache.pack).join(rel)
    }
    /// Makes the kept parent folders of a cache real folders, never links.
    fn prepare_cache_parent(&self, cache: &KeepCache) -> Option<()> {
        let mut path = self.work.join("caches");
        ensure_private_dir(&path).ok()?;
        path.push(&cache.pack);
        ensure_private_dir(&path).ok()?;
        let parts: Vec<_> = cache.rel.split('/').collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            path.push(part);
            ensure_private_dir(&path).ok()?;
        }
        Some(())
    }
    /// The cache folder's parent has no link in the export, so removing or adding the folder
    /// itself cannot reach out of the export.
    fn cache_parent_has_no_links(&self, cache: &KeepCache) -> bool {
        match cache.rel.rsplit_once('/') {
            Some((parent, _)) => no_links(&self.path, parent).is_ok(),
            None => true,
        }
    }
    fn restored(&self) -> bool {
        self.restored
            .lock()
            .map(|restored| *restored)
            .unwrap_or(false)
    }
    fn set_restored(&self, value: bool) {
        if let Ok(mut restored) = self.restored.lock() {
            *restored = value;
        }
    }
    /// Moves the kept caches into the export, replacing any copy that came from the checkout.
    /// With no kept cache, the export starts with no cache folder. Does nothing when the
    /// caches are already in the export.
    pub(super) fn restore_caches(&self) {
        if self.restored() {
            return;
        }
        for cache in &self.caches {
            if !self.cache_parent_has_no_links(cache) {
                continue;
            }
            let export = self.export_cache(cache);
            if remove_path(&export).is_err() {
                make_removable(&export);
                if remove_path(&export).is_err() {
                    continue;
                }
            }
            let kept = self.kept_cache(cache);
            let Ok(meta) = std::fs::symlink_metadata(&kept) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                let _ = remove_path(&kept);
                continue;
            }
            if self.prepare_cache_parent(cache).is_none() {
                continue;
            }
            let Some(parent) = export.parent() else {
                continue;
            };
            if std::fs::create_dir_all(parent).is_err() {
                continue;
            }
            if std::fs::rename(&kept, &export).is_err() {
                let _ = remove_path(&kept);
            }
        }
        self.set_restored(true);
    }
    /// Moves the caches out of the export into the kept cache folders. A link is never moved
    /// into a kept folder; it stays in the export until the export is removed. Does nothing
    /// when the caches are not in the export.
    pub(super) fn stash_caches(&self) {
        if !self.restored() {
            return;
        }
        for cache in &self.caches {
            if !self.cache_parent_has_no_links(cache) {
                continue;
            }
            let export = self.export_cache(cache);
            let Ok(meta) = std::fs::symlink_metadata(&export) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                let _ = remove_path(&export);
                continue;
            }
            if self.prepare_cache_parent(cache).is_none() {
                continue;
            }
            let kept = self.kept_cache(cache);
            if remove_path(&kept).is_err() {
                make_removable(&kept);
                if remove_path(&kept).is_err() {
                    continue;
                }
            }
            if std::fs::rename(&export, &kept).is_err() {
                let _ = remove_path(&export);
            }
        }
        self.set_restored(false);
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
                &full,
                std::fs::Permissions::from_mode(if entry.mode == "100755" { 0o755 } else { 0o644 }),
            )
            .map_err(|e| error(e.to_string()))?;
        }
        if let Some(stamp) = stamp(&full)
            && let Ok(mut stamps) = self.stamps.lock()
        {
            stamps.insert(path.to_owned(), stamp);
        }
        Ok(())
    }
    pub(crate) fn overlay(&self, paths: &[String]) -> Result<(), PackError> {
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
impl Drop for Tree {
    fn drop(&mut self) {
        self.stash_caches();
    }
}
