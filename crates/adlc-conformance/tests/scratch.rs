use adlc_conformance::fixture::Scratch;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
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

#[test]
fn removes_on_drop() {
    let root = TestRoot::new();
    let scratch = Scratch::new(&root.0, "normal").unwrap();
    let path = scratch.path.clone();
    fs::write(path.join("file"), "fixture").unwrap();
    drop(scratch);
    assert!(!path.exists());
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
fn removes_on_panic() {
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
            "keeps_and_prints_on_drop_and_panic",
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
fn refuses_base_replaced_by_symlink() {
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
