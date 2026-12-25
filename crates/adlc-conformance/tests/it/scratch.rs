use adlc_conformance::fixture::Scratch;
use adlc_conformance::test_paths::plain_canonical;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            // scratch: allow: TestRoot removes itself on drop and tests Scratch itself.
            let path = std::env::temp_dir().join(format!(
                "adlc-scratch-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test root: {error}"),
            }
        }
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run_without_keep(name: &str) -> bool {
    if std::env::var("ADLC_SCRATCH_UNKEPT_TEST").as_deref() == Ok(name) {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_SCRATCH_UNKEPT_TEST", name)
        .env_remove("ADLC_KEEP_SCRATCH")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    true
}

#[test]
#[cfg(unix)]
fn removes_on_drop() {
    if run_without_keep("scratch::removes_on_drop") {
        return;
    }
    let root = TestRoot::new();
    let scratch = Scratch::new(&root.0, "normal").unwrap();
    let path = scratch.path.clone();
    fs::write(path.join("file"), "fixture").unwrap();
    drop(scratch);
    assert!(!path.exists());
}

#[test]
fn rejects_invalid_labels() {
    let root = TestRoot::new();
    fs::create_dir(root.0.join("foo")).unwrap();
    for label in ["foo/", "foo\\", "a/b", "a\\b", ".", "..", ""] {
        let error = Scratch::new(&root.0, label)
            .err()
            .unwrap_or_else(|| panic!("accepted invalid label {label:?}"));
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{label:?}");
    }
}

#[test]
fn missing_scratch_drops_silently() {
    if let Some(which) = std::env::var_os("ADLC_SCRATCH_MISSING_CHILD") {
        let root = TestRoot::new();
        let base = root.0.join("base");
        let scratch = Scratch::new(&base, "missing").unwrap();
        fs::remove_dir(&scratch.path).unwrap();
        if which == "base" {
            fs::remove_dir(&base).unwrap();
        }
        drop(scratch);
        return;
    }
    for which in ["scratch", "base"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "scratch::missing_scratch_drops_silently",
                "--nocapture",
            ])
            .env("ADLC_SCRATCH_MISSING_CHILD", which)
            .env_remove("ADLC_KEEP_SCRATCH")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
#[cfg(not(unix))]
fn keeps_scratch_without_logging_on_non_unix() {
    if std::env::var_os("ADLC_SCRATCH_NON_UNIX_CHILD").is_some() {
        let root = TestRoot::new();
        let scratch = Scratch::new(&root.0, "kept").unwrap();
        let path = scratch.path.clone();
        fs::write(path.join("marker"), "untouched").unwrap();
        drop(scratch);
        assert!(path.join("marker").is_file());
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "scratch::keeps_scratch_without_logging_on_non_unix",
            "--nocapture",
        ])
        .env("ADLC_SCRATCH_NON_UNIX_CHILD", "1")
        .env_remove("ADLC_KEEP_SCRATCH")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn creates_distinct_direct_children() {
    let root = TestRoot::new();
    let first = Scratch::new(&root.0, "same").unwrap();
    let second = Scratch::new(&root.0, "same").unwrap();
    assert_ne!(first.path, second.path);
    assert_eq!(first.path.parent(), Some(root.0.as_path()));
    assert_eq!(second.path.parent(), Some(root.0.as_path()));
}

#[test]
fn refuses_another_child_of_the_base() {
    if run_without_keep("scratch::refuses_another_child_of_the_base") {
        return;
    }
    let root = TestRoot::new();
    let sibling = root.0.join("sibling");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("sentinel"), "untouched").unwrap();
    let mut scratch = Scratch::new(&root.0, "original").unwrap();
    let original = scratch.path.clone();
    scratch.path = sibling.clone();
    drop(scratch);
    assert!(sibling.join("sentinel").is_file());
    assert!(original.is_dir());
}

#[test]
#[cfg(unix)]
fn removes_on_panic() {
    if run_without_keep("scratch::removes_on_panic") {
        return;
    }
    let root = TestRoot::new();
    let scratch = Scratch::new(&root.0, "panic").unwrap();
    let path = scratch.path.clone();
    let result = std::panic::catch_unwind(move || {
        let _scratch = scratch;
        panic!("synthetic test panic");
    });
    assert!(result.is_err());
    assert!(!path.exists());
}

#[test]
fn keeps_and_prints_on_drop_and_panic() {
    if let Some(base) = std::env::var_os("ADLC_SCRATCH_CHILD_BASE") {
        let scratch = Scratch::new(Path::new(&base), "kept").unwrap();
        if std::env::var_os("ADLC_SCRATCH_CHILD_PANIC").is_some() {
            let _ = std::panic::catch_unwind(move || {
                let _scratch = scratch;
                panic!("synthetic test panic");
            });
        } else {
            drop(scratch);
        }
        return;
    }
    let root = TestRoot::new();
    for panic in [false, true] {
        let base = root.0.join(if panic { "panic" } else { "normal" });
        fs::create_dir(&base).unwrap();
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "scratch::keeps_and_prints_on_drop_and_panic",
            "--nocapture",
        ])
        .env("ADLC_SCRATCH_CHILD_BASE", &base)
        .env("ADLC_KEEP_SCRATCH", "1");
        if panic {
            cmd.env("ADLC_SCRATCH_CHILD_PANIC", "1");
        } else {
            cmd.env_remove("ADLC_SCRATCH_CHILD_PANIC");
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let path = fs::read_dir(&base)
            .unwrap()
            .next()
            .expect("kept folder")
            .unwrap()
            .path();
        assert!(path.is_dir());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("kept scratch folder: {}", path.display())),
            "{stderr}"
        );
    }
}

#[test]
#[cfg(unix)]
fn refuses_scratch_path_replaced_by_symlink() {
    if run_without_keep("scratch::refuses_scratch_path_replaced_by_symlink") {
        return;
    }
    let root = TestRoot::new();
    let outside = root.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "untouched").unwrap();
    let scratch = Scratch::new(&root.0, "link").unwrap();
    let path = scratch.path.clone();
    fs::remove_dir(&path).unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    drop(scratch);
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(outside.join("sentinel").is_file());
}

#[test]
fn refuses_path_outside_original_root() {
    if run_without_keep("scratch::refuses_path_outside_original_root") {
        return;
    }
    let root = TestRoot::new();
    let base = root.0.join("base");
    let outside = root.0.join("outside");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "untouched").unwrap();
    let mut scratch = Scratch::new(&base, "escape").unwrap();
    let original = scratch.path.clone();
    scratch.path = outside.clone();
    drop(scratch);
    assert!(outside.join("sentinel").is_file());
    assert!(original.is_dir());
}

#[test]
#[cfg(unix)]
fn refuses_symlink_base_with_trailing_dot() {
    let root = TestRoot::new();
    let real = root.0.join("real");
    let link = root.0.join("link");
    fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(Scratch::new(&link.join("."), "fixture").is_err());
}

#[test]
#[cfg(unix)]
fn refuses_replaced_scratch_directory() {
    if run_without_keep("scratch::refuses_replaced_scratch_directory") {
        return;
    }
    let root = TestRoot::new();
    let scratch = Scratch::new(&root.0, "replacement").unwrap();
    let path = scratch.path.clone();
    fs::rename(&path, root.0.join("original")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("marker"), "untouched").unwrap();
    drop(scratch);
    assert!(path.join("marker").is_file());
}

#[test]
#[cfg(unix)]
fn refuses_replaced_base_directory() {
    if run_without_keep("scratch::refuses_replaced_base_directory") {
        return;
    }
    let root = TestRoot::new();
    let base = root.0.join("base");
    fs::create_dir(&base).unwrap();
    let scratch = Scratch::new(&base, "replacement").unwrap();
    let path = scratch.path.clone();
    fs::rename(&base, root.0.join("original-base")).unwrap();
    fs::create_dir(&base).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("marker"), "untouched").unwrap();
    drop(scratch);
    assert!(path.join("marker").is_file());
}

#[test]
#[cfg(unix)]
fn refuses_base_replaced_by_symlink() {
    if run_without_keep("scratch::refuses_base_replaced_by_symlink") {
        return;
    }
    let root = TestRoot::new();
    let base = root.0.join("base");
    let other = root.0.join("other");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&other).unwrap();
    let scratch = Scratch::new(&base, "base-link").unwrap();
    let name = scratch.path.file_name().unwrap();
    let other_child = other.join(name);
    fs::create_dir(&other_child).unwrap();
    fs::write(other_child.join("sentinel"), "untouched").unwrap();
    fs::rename(&base, root.0.join("original-base")).unwrap();
    std::os::unix::fs::symlink(&other, &base).unwrap();
    drop(scratch);
    assert!(other_child.join("sentinel").is_file());
}

#[test]
#[cfg(unix)]
fn removes_folder_without_following_inner_symlink() {
    if run_without_keep("scratch::removes_folder_without_following_inner_symlink") {
        return;
    }
    let root = TestRoot::new();
    let outside = root.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "untouched").unwrap();
    let scratch = Scratch::new(&root.0, "inner-link").unwrap();
    let path = scratch.path.clone();
    std::os::unix::fs::symlink(&outside, path.join("link")).unwrap();
    drop(scratch);
    assert!(!path.exists());
    assert!(outside.join("sentinel").is_file());
}

// Every test folder comes from `Scratch`, which removes it when the test ends.
// The lint below fails when Rust code under `crates/` names the system temporary
// folder or Cargo's test temporary folder directly. A line with a real reason to
// name one, such as production code or a path that is never made, carries a
// `scratch: allow` comment on the same line or on the line just before it.

const MARKER: &str = "scratch: allow";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "target" {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn test_folders_come_from_scratch() {
    // Build the needles at run time, so this file does not match itself.
    let needles = [
        ["CARGO_TARGET_", "TMPDIR"].concat(),
        ["env::", "temp_dir"].concat(),
    ];
    let root = adlc_conformance::vectors::repo_root();
    let fixture = root.join("crates/adlc-conformance/src/fixture.rs");
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    files.sort();
    let mut found = Vec::new();
    for file in files.iter().filter(|file| **file != fixture) {
        let text = fs::read_to_string(file).unwrap();
        let mut previous = "";
        for (index, line) in text.lines().enumerate() {
            if needles.iter().any(|needle| line.contains(needle.as_str()))
                && !line.contains(MARKER)
                && !previous.contains(MARKER)
            {
                found.push(format!(
                    "{}:{}: {}",
                    file.strip_prefix(&root).unwrap_or(file).display(),
                    index + 1,
                    line.trim()
                ));
            }
            previous = line;
        }
    }
    assert!(
        found.is_empty(),
        "These lines name a temporary folder directly, so their test folders are never removed.\n\
         Use adlc_conformance::fixture::Scratch::temp, adlc_conformance::target_scratch! or Scratch::new,\n\
         and keep the guard alive until the test ends. If the line makes no test folder,\n\
         add a `// {MARKER}: <reason>` comment on it or on the line before it.\n{}",
        found.join("\n")
    );
}

#[test]
fn enclosing_checkout_finds_a_git_entry_above_the_folder() {
    let repo = Scratch::temp("enclosing-checkout");
    let nested = repo.join("target").join("tmp");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(repo.join(".git")).unwrap();
    let found = adlc_conformance::fixture::enclosing_checkout(&nested).unwrap();
    assert_eq!(
        fs::canonicalize(found).unwrap(),
        fs::canonicalize(&repo).unwrap()
    );
}

#[test]
fn outside_git_scratch_has_no_enclosing_checkout_and_is_removed() {
    let outside = adlc_conformance::fixture::outside_git_scratch("outside-git");
    assert!(outside.is_dir());
    assert_eq!(
        adlc_conformance::fixture::enclosing_checkout(&outside),
        None
    );
    // A scratch folder in Cargo's target folder has the target folder's enclosing checkout: the
    // checkout by default, or none when CARGO_TARGET_DIR points outside it.
    let target = adlc_conformance::target_scratch!("inside-target");
    // Plain, as the scratch path is: on Windows, canonicalize adds a `\\?\` prefix.
    // scratch: allow: this names Cargo's folder to compare with, and makes no folder.
    let target_dir = plain_canonical(env!("CARGO_TARGET_TMPDIR"));
    let target_checkout = adlc_conformance::fixture::enclosing_checkout(&target);
    assert_eq!(
        target_checkout,
        adlc_conformance::fixture::enclosing_checkout(&target_dir)
    );
    if let Some(checkout) =
        adlc_conformance::fixture::enclosing_checkout(Path::new(env!("CARGO_MANIFEST_DIR")))
        && target_dir.starts_with(plain_canonical(checkout))
    {
        assert!(target_checkout.is_some(), "{}", target.display());
    }
    #[cfg(unix)]
    {
        let path = outside.path.clone();
        drop(outside);
        assert!(!path.exists());
    }
}

fn cargo_workspace_of(folder: &Path) -> PathBuf {
    let output = std::process::Command::new("cargo")
        .args([
            "locate-project",
            "--workspace",
            "--message-format",
            "plain",
            "--offline",
        ])
        .current_dir(folder)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())
}

// A fixture in Cargo's target folder sits inside the checkout under test. A cargo command there
// must not find the workspace of that checkout, or a `cargo test` check builds and runs its tests.
#[test]
fn cargo_in_a_target_scratch_folder_does_not_find_the_enclosing_workspace() {
    let scratch = adlc_conformance::target_scratch!("cargo-fence");
    assert_eq!(
        plain_canonical(cargo_workspace_of(scratch.path())),
        plain_canonical(scratch.path().parent().unwrap().join("Cargo.toml"))
    );

    // Cargo's scratch folder outside the checkout can have another name than `target` and no
    // `CACHEDIR.TAG`. `target_scratch!` always writes the fence there. `Scratch::under` keeps its
    // check of the folder name and the tag for the other callers.
    let root = adlc_conformance::fixture::outside_git_scratch("custom-cargo-target");
    let tmp = root.path().join("build-folder").join("tmp");
    let inside = Scratch::under_target(&tmp, "cargo-fence");
    assert_eq!(
        plain_canonical(cargo_workspace_of(inside.path())),
        plain_canonical(tmp.join("Cargo.toml"))
    );
    let plain_tmp = root.path().join("plain-folder").join("tmp");
    let _plain = Scratch::under(&plain_tmp, "no-fence");
    assert!(!plain_tmp.join("Cargo.toml").exists());
    for (folder, marker) in [
        ("cache-marker", "CACHEDIR.TAG"),
        ("rustc-marker", ".rustc_info.json"),
    ] {
        let target = root.path().join(folder);
        fs::create_dir(&target).unwrap();
        fs::write(target.join(marker), "").unwrap();
        let tmp = target.join("tmp");
        let marked = Scratch::under(&tmp, "cargo-fence");
        assert_eq!(
            plain_canonical(cargo_workspace_of(marked.path())),
            plain_canonical(tmp.join("Cargo.toml"))
        );
    }
}
