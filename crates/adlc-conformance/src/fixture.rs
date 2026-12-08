//! Copies of test repositories, and running their test commands.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// On Unix, deletes its folder on drop unless `ADLC_KEEP_SCRATCH=1`.
/// On other platforms, keeps the folder to avoid deleting a replacement.
pub struct Scratch {
    pub path: PathBuf,
    // Non-Unix keeps folders: path checks alone cannot detect replacement.
    #[cfg(unix)]
    base: PathBuf,
    #[cfg(unix)]
    canonical_base: PathBuf,
    #[cfg(unix)]
    name: std::ffi::OsString,
    #[cfg(unix)]
    base_identity: (u64, u64),
    #[cfg(unix)]
    scratch_identity: (u64, u64),
}

#[cfg(unix)]
fn identity(metadata: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

/// The manifest that [`fence_cargo`] writes: an empty workspace with no members.
const CARGO_FENCE: &str = "# Written by the adlc-next test fixtures. A cargo command in a scratch folder below\n\
# stops at this empty workspace and fails at once. Without it, cargo finds the\n\
# workspace that holds this target folder, then builds and runs its tests.\n\
[workspace]\n";

/// Writes [`CARGO_FENCE`] as `Cargo.toml` into `base` when `base` is Cargo's
/// scratch folder (`CARGO_TARGET_TMPDIR`): `tmp` in a folder named `target`, or
/// in a folder that Cargo marked with `CACHEDIR.TAG`.
///
/// A fixture repository there with no `Cargo.toml` of its own sits inside the
/// checkout under test. Without the fence, a `cargo test` in the fixture runs
/// the tests of that checkout: it builds every crate that is not built yet, and
/// waits for the build lock of every other test that does the same. A test
/// archive holds no build state, so there it builds the whole workspace.
fn fence_cargo(base: &Path) -> io::Result<()> {
    let target = base
        .parent()
        .filter(|_| base.file_name() == Some("tmp".as_ref()));
    if !target.is_some_and(|target| {
        target.file_name() == Some("target".as_ref()) || target.join("CACHEDIR.TAG").is_file()
    }) {
        return Ok(());
    }
    let path = base.join("Cargo.toml");
    if fs::read_to_string(&path).is_ok_and(|found| found == CARGO_FENCE) {
        return Ok(());
    }
    // Write through a rename, so another test never reads half of the file.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let partial = base.join(format!(
        "Cargo.toml.{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&partial, CARGO_FENCE)
        .and_then(|()| fs::rename(&partial, &path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&partial);
        })
}

impl Scratch {
    /// Makes a new empty folder under `base`, named after `label`.
    pub fn new(base: &Path, label: &str) -> io::Result<Self> {
        if label.is_empty()
            || matches!(label, "." | "..")
            || label.contains(['/', '\\'])
            || !matches!(
                (
                    Path::new(label).components().next(),
                    Path::new(label).components().nth(1)
                ),
                (Some(Component::Normal(_)), None)
            )
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch label must be a single folder name",
            ));
        }
        fs::create_dir_all(base)?;
        fence_cargo(base)?;
        // Strip trailing `.` and separators before checking the base itself.
        let checked_base: PathBuf = base.components().collect();
        let base_metadata = fs::symlink_metadata(&checked_base)?;
        if base_metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch base must not be a symlink",
            ));
        }
        #[cfg(unix)]
        let canonical_base = fs::canonicalize(base)?;
        #[cfg(not(unix))]
        fs::canonicalize(base)?;
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        loop {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let name =
                std::ffi::OsString::from(format!("{label}-{}-{nanos}-{n}", std::process::id()));
            let path = base.join(&name);
            match fs::create_dir(&path) {
                Ok(()) => {
                    #[cfg(unix)]
                    let scratch_identity = identity(&fs::symlink_metadata(&path)?);
                    return Ok(Self {
                        path,
                        #[cfg(unix)]
                        base: base.to_owned(),
                        #[cfg(unix)]
                        canonical_base,
                        #[cfg(unix)]
                        name,
                        #[cfg(unix)]
                        base_identity: identity(&base_metadata),
                        #[cfg(unix)]
                        scratch_identity,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    #[cfg(unix)]
    fn remove(&self) -> io::Result<()> {
        if self.path != self.base.join(&self.name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch path changed",
            ));
        }
        let checked_base: PathBuf = self.base.components().collect();
        let base_metadata = fs::symlink_metadata(&checked_base)?;
        if base_metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch base is a symlink",
            ));
        }
        if identity(&base_metadata) != self.base_identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch base identity changed",
            ));
        }
        if fs::canonicalize(&self.base)? != self.canonical_base {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch base changed",
            ));
        }
        let scratch_metadata = fs::symlink_metadata(&self.path)?;
        if scratch_metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch path is a symlink",
            ));
        }
        if identity(&scratch_metadata) != self.scratch_identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch folder identity changed",
            ));
        }
        if fs::canonicalize(&self.path)? != self.canonical_base.join(&self.name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch path is not the original direct child",
            ));
        }
        // std::fs::remove_dir_all does not follow symlinks in the directory.
        fs::remove_dir_all(&self.path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let keep =
            std::env::var_os("ADLC_KEEP_SCRATCH").as_deref() == Some(std::ffi::OsStr::new("1"));
        if keep {
            eprintln!("kept scratch folder: {}", self.path.display());
        }
        #[cfg(unix)]
        if !keep
            && let Err(error) = self.remove()
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!(
                "could not remove scratch folder {}: {error}",
                self.path.display()
            );
        }
    }
}

impl Scratch {
    /// Makes a new empty folder under `base`, like [`Scratch::new`], and panics
    /// with the next step when the folder cannot be made.
    pub fn under(base: &Path, label: &str) -> Self {
        Self::new(base, label).unwrap_or_else(|error| {
            panic!(
                "cannot make a scratch folder {label:?} under {}: {error}. Check that the folder is writable and has free space.",
                base.display()
            )
        })
    }

    /// Makes a new empty folder under the system temporary folder, outside every
    /// checkout.
    pub fn temp(label: &str) -> Self {
        Self::under(&std::env::temp_dir(), label)
    }
}

/// The folder that holds a `.git` entry at or above `path`, if any.
///
/// Repository discovery in adlc-next and in git walks up the same way, so a
/// folder with no such ancestor is outside every git repository.
pub fn enclosing_checkout(path: &Path) -> Option<PathBuf> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    // Check the resolved path too: discovery resolves links before it walks up.
    let resolved = fs::canonicalize(&path).ok();
    [Some(path), resolved]
        .into_iter()
        .flatten()
        .find_map(|path| {
            path.ancestors()
                .find(|folder| folder.join(".git").symlink_metadata().is_ok())
                .map(Path::to_path_buf)
        })
}

/// Makes a new empty folder outside every git repository, under the system
/// temporary folder.
///
/// Use it for a test that needs no enclosing repository, or no open run in one.
/// Do not use [`target_scratch!`] for that: Cargo's target folder sits inside
/// the checkout under test. When adlc-next builds its own checkout with a run
/// open, a command in such a folder finds that repository and its run.
///
/// Panics with the next step when the temporary folder is inside a repository,
/// so such a test cannot see an enclosing run and pass or fail by chance.
pub fn outside_git_scratch(label: &str) -> Scratch {
    let scratch = Scratch::temp(label);
    if let Some(checkout) = enclosing_checkout(&scratch.path) {
        panic!(
            "the scratch folder {} must be outside every git repository, but {} holds a .git entry. Set TMPDIR to a folder outside every git repository.",
            scratch.path.display(),
            checkout.display()
        );
    }
    scratch
}

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<std::ffi::OsStr> for Scratch {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path.as_os_str()
    }
}

/// Makes a [`Scratch`] folder under the test crate's `CARGO_TARGET_TMPDIR`.
///
/// Use it only in integration tests, where Cargo sets that variable. Unit tests
/// use [`Scratch::temp`].
#[macro_export]
macro_rules! target_scratch {
    ($label:expr) => {
        $crate::fixture::Scratch::under(::std::path::Path::new(env!("CARGO_TARGET_TMPDIR")), $label)
    };
}

/// Makes `to` a hard link to `from`, or a copy when a link is not possible.
///
/// Use it for large files such as the binary under test, so each scratch folder
/// does not hold its own copy. Do not use it when the test writes into `to` in
/// place, because a write through a link also changes `from`.
pub fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(from, to).map(|_| ()),
    }
}

/// Whether a tool-before vector needs Unix symlink support.
pub fn needs_symlinks(input: &serde_json::Value) -> bool {
    input["fixture"]["symlinks"]
        .as_array()
        .is_some_and(|links| !links.is_empty())
}

/// Builds a tool-before fixture and expands `{fixture}` in its input.
/// Keep the returned scratch folder alive until the decision has been checked.
pub fn materialise_paths(
    base: &Path,
    input: &mut serde_json::Value,
) -> Result<Option<Scratch>, String> {
    let Some(fixture) = input.get("fixture") else {
        return Ok(None);
    };
    crate::schema::check_path_fixture(fixture)?;
    let scratch = Scratch::new(base, "paths").map_err(|e| e.to_string())?;
    let root = fs::canonicalize(&scratch.path).map_err(|e| e.to_string())?;
    let text_root = root.to_string_lossy();
    #[cfg(windows)]
    let text_root = {
        if text_root.starts_with(r"\\?\UNC\") {
            return Err(
                "UNC fixture roots are unsupported; run the vectors on a local drive".into(),
            );
        }
        text_root
            .strip_prefix(r"\\?\")
            .unwrap_or(&text_root)
            .replace('\\', "/")
    };
    // Create all real entries before links, so no write can follow a fixture link.
    for key in ["dirs", "files"] {
        for entry in fixture[key].as_array().into_iter().flatten() {
            let path = root.join(entry.as_str().expect("checked fixture name"));
            if key == "dirs" {
                fs::create_dir_all(path).map_err(|e| e.to_string())?;
            } else {
                fs::create_dir_all(path.parent().expect("relative file has parent"))
                    .map_err(|e| e.to_string())?;
                fs::write(path, "").map_err(|e| e.to_string())?;
            }
        }
    }
    let links: Vec<_> = fixture["symlinks"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    #[cfg(not(unix))]
    if !links.is_empty() {
        return Err("symlink fixtures need a Unix host; run these vectors on Unix".into());
    }
    for link in &links {
        let path = root.join(link["path"].as_str().expect("checked link path"));
        fs::create_dir_all(path.parent().expect("relative link has parent"))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    for link in &links {
        let path = root.join(link["path"].as_str().expect("checked link path"));
        let target = link["target"].as_str().expect("checked link target");
        let target = if target.starts_with("{fixture}") {
            PathBuf::from(target.replacen("{fixture}", &root.to_string_lossy(), 1))
        } else {
            PathBuf::from(target)
        };
        std::os::unix::fs::symlink(target, path).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    for link in &links {
        let path = root.join(link["path"].as_str().expect("checked link path"));
        check_link_on_disk(&root, &path)?;
    }
    fn expand(value: &mut serde_json::Value, root: &str) {
        match value {
            serde_json::Value::String(text) => *text = text.replace("{fixture}", root),
            serde_json::Value::Array(items) => {
                for item in items {
                    expand(item, root);
                }
            }
            serde_json::Value::Object(fields) => {
                for item in fields.values_mut() {
                    expand(item, root);
                }
            }
            _ => {}
        }
    }
    for key in ["context", "request"] {
        if let Some(value) = input.get_mut(key) {
            expand(value, &text_root);
        }
    }
    input
        .as_object_mut()
        .expect("fixture input is an object")
        .remove("fixture");
    Ok(Some(scratch))
}

/// Check real ancestors too, including dangling targets, without reading files.
#[cfg(unix)]
fn check_link_on_disk(root: &Path, path: &Path) -> Result<(), String> {
    use std::collections::VecDeque;

    let mut pending: VecDeque<_> = path
        .components()
        .map(|part| part.as_os_str().to_os_string())
        .collect();
    let mut resolved = PathBuf::new();
    let mut seen = std::collections::HashSet::new();
    let mut hops = 0;
    while let Some(part) = pending.pop_front() {
        if part == "/" {
            resolved = PathBuf::from("/");
        } else if part == ".." {
            resolved.pop();
        } else if part != "." {
            resolved.push(part);
            match fs::symlink_metadata(&resolved) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    // A terminal loop is deliberate test data, not a resolved target.
                    if !seen.insert((resolved.clone(), pending.clone())) {
                        return if pending.is_empty() {
                            Ok(())
                        } else {
                            Err("fixture link prefix loops; fix the symlink chain".into())
                        };
                    }
                    hops += 1;
                    if hops > 40 {
                        return Err(
                            "fixture link needs more than 40 hops; fix the symlink chain".into(),
                        );
                    }
                    let target = fs::read_link(&resolved).map_err(|e| e.to_string())?;
                    resolved.pop();
                    for part in target.components().rev() {
                        pending.push_front(part.as_os_str().to_os_string());
                    }
                }
                Ok(_) => resolved = fs::canonicalize(&resolved).map_err(|e| e.to_string())?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }
    if !resolved.starts_with(root) {
        return Err("fixture link target leaves scratch; keep it inside {fixture}".into());
    }
    Ok(())
}

/// Copies the folder `from` into `to`, leaving out `target/` build output.
/// Each name must be one plain path component, so a copy never leaves `to`.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "target" {
            continue;
        }
        let mut parts = Path::new(&name).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}: {name:?} is not a plain file name", from.display()),
            ));
        }
        let source = entry.path();
        let dest = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_tree(&source, &dest)?;
        } else {
            fs::copy(&source, &dest)?;
        }
    }
    Ok(())
}

/// Returns a stamp 2 s after both `now` and the previous stamp, so it is newer
/// than any build that started before `now`.
pub fn mutant_time(previous: Option<SystemTime>, now: SystemTime) -> SystemTime {
    now.max(previous.unwrap_or(now)) + Duration::from_secs(2)
}

/// The outcome of a test command.
pub struct Outcome {
    pub passed: bool,
    /// Standard output and error, for messages.
    pub output: String,
}

/// Runs a test command of a vector in `dir`, with build output in
/// `target_dir`. Only `cargo test …` is accepted, so a vector cannot run any
/// other program. It runs the cargo that runs this suite, with the words
/// after `cargo` as separate arguments and no shell.
pub fn run_test_command(command: &str, dir: &Path, target_dir: &Path) -> Result<Outcome, String> {
    let words: Vec<&str> = command.split_whitespace().collect();
    let ["cargo", "test", args @ ..] = words.as_slice() else {
        return Err(format!(
            "test command {command:?} is not `cargo test …`; the Rust test repository runs only cargo test"
        ));
    };
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = crate::core::isolated_command(&cargo)
        .arg("test")
        .args(args)
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", target_dir)
        .output()
        .map_err(|e| format!("cannot run {command:?} in {}: {e}", dir.display()))?;
    Ok(Outcome {
        passed: output.status.success(),
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    })
}

/// Replaces `from` with `to` on line `line` (from 1) of `text`. Fails unless
/// `from` appears exactly once on that line.
pub fn replace_on_line(text: &str, line: usize, from: &str, to: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len() + to.len());
    let mut found = false;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        if index + 1 == line {
            let count = raw.matches(from).count();
            if count != 1 {
                return Err(format!(
                    "line {line} holds {from:?} {count} times; it must hold it once"
                ));
            }
            out.push_str(&raw.replacen(from, to, 1));
            found = true;
        } else {
            out.push_str(raw);
        }
    }
    if found {
        Ok(out)
    } else {
        Err(format!("the file has no line {line}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutant_time_follows_a_slow_build() {
        let start = UNIX_EPOCH + Duration::from_secs(100);
        let previous = start + Duration::from_secs(18);
        let now = start + Duration::from_secs(25);
        let last_build = start + Duration::from_secs(21);
        let stamp = mutant_time(Some(previous), now);
        assert!(
            stamp > last_build,
            "mutant stamp must follow the last build"
        );
        assert_eq!(stamp, now + Duration::from_secs(2));
    }

    #[test]
    fn mutant_time_advances_when_the_clock_stalls_or_goes_backwards() {
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let first = mutant_time(None, now);
        let second = mutant_time(Some(first), now);
        let third = mutant_time(Some(second), now - Duration::from_secs(5));
        assert_eq!(first, now + Duration::from_secs(2));
        assert_eq!(second, first + Duration::from_secs(2));
        assert_eq!(third, second + Duration::from_secs(2));
    }

    #[test]
    fn only_nonempty_symlink_fixtures_need_symlinks() {
        for input in [
            serde_json::json!({}),
            serde_json::json!({"fixture": {"dirs": ["repo"]}}),
            serde_json::json!({"fixture": {"files": ["repo/a"], "symlinks": []}}),
        ] {
            assert!(!needs_symlinks(&input), "{input}");
        }
        let cases = crate::vectors::load("path-rules/tool-before.jsonl").unwrap();
        let mut symlinks = 0;
        let mut plain = 0;
        for case in cases {
            let count = case.value["fixture"]["symlinks"]
                .as_array()
                .map_or(0, Vec::len);
            assert_eq!(needs_symlinks(&case.value), count > 0, "{}", case.id());
            if count > 0 {
                symlinks += 1;
            } else if case.value.get("fixture").is_some() {
                plain += 1;
            }
        }
        assert!(symlinks > 0 && plain > 0);
    }

    #[test]
    fn dirs_only_fixture_expands_to_a_shell_safe_existing_path() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let mut input = serde_json::json!({
            "fixture": {"dirs": ["repo/src"], "files": ["repo/src/a.rs"]},
            "context": {"root": "{fixture}/repo"},
            "request": {"command": "cp -s {fixture}/repo/src/a.rs src/s.rs"}
        });
        let _scratch = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = input["context"]["root"].as_str().unwrap();
        assert!(!root.contains('\\'), "shell path must use /: {root}");
        assert!(Path::new(root).is_absolute(), "{root}");
        assert!(Path::new(root).join("src/a.rs").is_file(), "{root}");
        assert_eq!(
            input["request"]["command"],
            format!("cp -s {root}/src/a.rs src/s.rs")
        );
        assert!(input.get("fixture").is_none());
    }

    #[test]
    #[cfg(unix)]
    fn path_fixture_rejects_escape_through_another_link() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let mut input = serde_json::json!({"fixture":{"symlinks":[
            {"path":"a/b","target":".."},
            {"path":"c","target":"a/b/.."}
        ]}});
        let error = materialise_paths(&base, &mut input)
            .err()
            .expect("fixture must not leave scratch");
        assert!(error.contains("leaves scratch"), "{error}");
    }

    #[test]
    #[cfg(unix)]
    fn path_fixture_allows_a_safe_link_chain() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let mut input = serde_json::json!({"fixture":{
            "dirs":["inside"],
            "symlinks":[
                {"path":"a/b","target":".."},
                {"path":"c","target":"a/b/inside"}
            ]
        }});
        let scratch = materialise_paths(&base, &mut input).unwrap().unwrap();
        assert_eq!(
            fs::canonicalize(scratch.path.join("c")).unwrap(),
            fs::canonicalize(scratch.path.join("inside")).unwrap()
        );
    }

    #[test]
    #[cfg(unix)]
    fn path_fixture_keeps_relative_link_targets() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let mut input = serde_json::json!({
            "fixture": {
                "files": ["repo/src/outside/x"],
                "symlinks": [{"path":"repo/src/out", "target":"outside"}]
            },
            "context": {"root":"{fixture}/repo"}
        });
        let _scratch = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = Path::new(input["context"]["root"].as_str().unwrap());
        assert_eq!(
            fs::read_link(root.join("src/out")).unwrap(),
            Path::new("outside")
        );
        assert_eq!(
            fs::canonicalize(root.join("src/out/x")).unwrap(),
            fs::canonicalize(root.join("src/outside/x")).unwrap()
        );
    }

    #[test]
    #[cfg(unix)]
    fn path_fixture_expands_absolute_link_targets() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src", "outside"],
                "symlinks": [{"path":"repo/src/out", "target":"{fixture}/outside"}]
            },
            "context": {"root":"{fixture}/repo"}
        });
        let scratch = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = fs::canonicalize(&scratch.path).unwrap();
        assert_eq!(
            fs::read_link(root.join("repo/src/out")).unwrap(),
            root.join("outside")
        );
    }

    #[test]
    fn runs_only_cargo_test() {
        let here = Path::new(".");
        for bad in ["", "sh -c true", "cargo build", "rm -rf x"] {
            let err = run_test_command(bad, here, here).err().unwrap_or_default();
            assert!(err.contains("not `cargo test"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn replaces_once_on_the_line() {
        let text = "a > 1\nb > 2\n";
        assert_eq!(
            replace_on_line(text, 2, ">", ">=").unwrap(),
            "a > 1\nb >= 2\n"
        );
        assert!(
            replace_on_line(text, 3, ">", ">=")
                .unwrap_err()
                .contains("no line 3")
        );
        assert!(
            replace_on_line("a > b > c\n", 1, ">", "<")
                .unwrap_err()
                .contains("2 times")
        );
        assert!(
            replace_on_line(text, 1, "<", ">")
                .unwrap_err()
                .contains("0 times")
        );
    }
}
