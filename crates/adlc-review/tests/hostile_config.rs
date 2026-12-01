//! A review snapshot reads the working tree with trusted git. Programs that the clone's
//! config or PATH names inside the checkout must not run.
#![cfg(unix)]
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

const MARKERS: [&str; 7] = [
    "git",
    "filter",
    "textconv",
    "fsmonitor",
    "hook",
    "alias",
    "file-hook",
];

fn git(top: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn temp(label: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "adlc-review-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write a script that leaves `<markers>/<name>` and passes stdin through.
fn script(path: &Path, markers: &Path, name: &str) {
    std::fs::write(
        path,
        format!("#!/bin/sh\n: > '{}'\ncat\n", markers.join(name).display()),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A committed clone with hostile clone config, attributes, hooks and a planted `git`.
fn hostile_repo() -> (PathBuf, PathBuf) {
    let top = temp("hostile");
    let markers = temp("hostile-markers");
    git(&top, &["init", "-q", "--initial-branch=master"]);
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::create_dir_all(top.join("bin")).unwrap();
    std::fs::write(top.join("src/a.rs"), "original\n").unwrap();
    script(&top.join("bin/git"), &markers, "git");
    git(&top, &["add", "."]);
    git(
        &top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Fixture base",
        ],
    );
    for name in MARKERS {
        script(&markers.join(format!("{name}.sh")), &markers, name);
    }
    let program = |name: &str| markers.join(format!("{name}.sh")).display().to_string();
    std::fs::write(markers.join("excludes"), "hidden.txt\n").unwrap();
    for (key, value) in [
        ("user.name", "Fixture".to_string()),
        ("user.email", "fixture@example.test".to_string()),
        ("core.autocrlf", "false".to_string()),
        ("filter.evil.clean", program("filter")),
        ("filter.evil.smudge", program("filter")),
        ("filter.evil.required", "true".to_string()),
        ("diff.evil.textconv", program("textconv")),
        ("core.fsmonitor", program("fsmonitor")),
        ("hook.evil.command", program("hook")),
        ("hook.evil.event", "post-index-change".to_string()),
        ("alias.add", format!("!{}", program("alias"))),
        ("alias.diff", format!("!{}", program("alias"))),
        (
            "core.excludesFile",
            markers.join("excludes").display().to_string(),
        ),
    ] {
        git(&top, &["config", "--local", key, &value]);
    }
    std::fs::write(
        top.join(".git/info/attributes"),
        "* filter=evil diff=evil\n",
    )
    .unwrap();
    script(
        &top.join(".git/hooks/post-index-change"),
        &markers,
        "file-hook",
    );
    (top, markers)
}

fn reexec(name: &str, top: &Path, markers: &Path) {
    let path = std::env::join_paths(
        std::iter::once(top.join("bin"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .current_dir(top)
        .env("ADLC_HOSTILE_TOP", top)
        .env("ADLC_HOSTILE_MARKERS", markers)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn child() -> Option<(PathBuf, PathBuf)> {
    Some((
        std::env::var_os("ADLC_HOSTILE_TOP")?.into(),
        std::env::var_os("ADLC_HOSTILE_MARKERS")?.into(),
    ))
}

#[test]
fn review_snapshot_ignores_hostile_clone_config() {
    let name = "review_snapshot_ignores_hostile_clone_config";
    let Some((top, markers)) = child() else {
        let (top, markers) = hostile_repo();
        let base = git(&top, &["rev-parse", "HEAD^{tree}"]);
        std::fs::write(markers.join("base"), &base).unwrap();
        std::fs::write(top.join("src/a.rs"), "changed\n").unwrap();
        std::fs::write(top.join("hidden.txt"), "visible to review\n").unwrap();
        reexec(name, &top, &markers);
        let tree = std::fs::read_to_string(markers.join("tree")).unwrap();
        assert_eq!(
            git(&top, &["cat-file", "blob", &format!("{tree}:src/a.rs")]),
            "changed"
        );
        for marker in MARKERS {
            assert!(!markers.join(marker).exists(), "{marker} ran");
        }
        return;
    };
    // The child's PATH starts with the planted git, so it runs only adlc-review code.
    let base = std::fs::read_to_string(markers.join("base")).unwrap();
    let tree = adlc_review::snapshot::tree(&top).unwrap();
    std::fs::write(markers.join("tree"), &tree).unwrap();
    let paths = adlc_review::snapshot::paths(&top, &base, &tree).unwrap();
    assert_eq!(paths, ["hidden.txt", "src/a.rs"]);
    let diff = adlc_review::snapshot::unified_diff(&top, &base, &tree).unwrap();
    assert!(diff.contains("+changed"), "{diff}");
    for marker in MARKERS {
        assert!(!markers.join(marker).exists(), "{marker} ran");
    }
}
