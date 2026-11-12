#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

pub fn scratch(label: &str) -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "pack-{label}-{}-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "--quiet"]);
    path
}

pub fn git(top: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

pub fn commit(top: &Path) {
    git(top, &["add", "."]);
    git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    );
}

pub fn fixture(top: &Path) {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/rust/test-repo");
    for path in ["Cargo.toml", "Cargo.lock", "src/lib.rs", "tests/passing.rs"] {
        let target = top.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(source.join(path), target).unwrap();
    }
    std::fs::write(top.join(".gitignore"), "/target\n").unwrap();
    commit(top);
}

/// Re-run one scenario with a child-only environment. Every command it starts,
/// including built-in static checks, inherits its private Cargo target folder.
pub fn isolate_cargo(name: &str) -> bool {
    if std::env::var("ADLC_PACK_SCENARIO").as_deref() == Ok(name) {
        return true;
    }
    let target = scratch("isolated-cargo").join("isolated-cargo-target");
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_PACK_SCENARIO", name)
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated scenario {name} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
