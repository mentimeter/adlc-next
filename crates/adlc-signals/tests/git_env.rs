use adlc_signals::read_diff;
use std::{path::Path, process::Command};

fn git(top: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let out = command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .current_dir(top)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn inherited_git_environment_does_not_redirect_diff() {
    if let Some(top) = std::env::var_os("SIGNALS_ENV_CHILD") {
        let top = Path::new(&top);
        let diff = read_diff(top, Some("HEAD")).unwrap();
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "change.rs");
        assert_eq!(diff.files[0].new.as_deref(), Some("fn after() {}\n"));
        assert!(!top.join(".git/external-ran").exists());
        return;
    }
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("signals-env-{}", std::process::id()));
    let top = root.join("repo");
    let other = root.join("other");
    for path in [&top, &other] {
        std::fs::create_dir_all(path).unwrap();
        git(path, &["init", "--quiet"]);
        let name = if path == &top {
            "change.rs"
        } else {
            "other.rs"
        };
        std::fs::write(path.join(name), "fn before() {}\n").unwrap();
        git(path, &["add", "."]);
        git(
            path,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "Fixture",
            ],
        );
    }
    std::fs::write(top.join("change.rs"), "fn after() {}\n").unwrap();
    let config = root.join("config");
    std::fs::write(&config, "[core]\n bare = true\n").unwrap();
    let mut failures = vec![];
    for kind in [
        "dir",
        "index",
        "config-count",
        "config-parameters",
        "config-global",
        "config-system",
        "external",
    ] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "inherited_git_environment_does_not_redirect_diff",
                "--nocapture",
            ])
            .env("SIGNALS_ENV_CHILD", &top);
        match kind {
            "dir" => {
                child.env("GIT_DIR", other.join(".git"));
            }
            "index" => {
                child.env("GIT_INDEX_FILE", other.join(".git/index"));
            }
            "config-count" => {
                child
                    .env("GIT_CONFIG_COUNT", "1")
                    .env("GIT_CONFIG_KEY_0", "core.bare")
                    .env("GIT_CONFIG_VALUE_0", "true");
            }
            "config-parameters" => {
                child.env("GIT_CONFIG_PARAMETERS", "'core.bare'='true'");
            }
            "config-global" => {
                child.env("GIT_CONFIG_GLOBAL", &config);
            }
            "config-system" => {
                child
                    .env("GIT_CONFIG_SYSTEM", &config)
                    .env("GIT_CONFIG_NOSYSTEM", "0");
            }
            _ => {
                child.env("GIT_EXTERNAL_DIFF", "echo ran > .git/external-ran; exit 1");
            }
        }
        let output = child.output().unwrap();
        if !output.status.success() {
            failures.push(format!(
                "{kind}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn system_autocrlf_checkout_is_clean() {
    if let Some(top) = std::env::var_os("SIGNALS_CRLF_CHILD") {
        let diff = read_diff(Path::new(&top), Some("HEAD")).unwrap();
        assert!(diff.files.is_empty(), "{diff:?}");
        return;
    }
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "signals-crlf-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "--quiet"]);
    std::fs::write(root.join("a.rs"), "a\n").unwrap();
    git(&root, &["add", "."]);
    git(
        &root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Fixture",
        ],
    );
    std::fs::remove_file(root.join("a.rs")).unwrap();
    git(
        &root,
        &["-c", "core.autocrlf=true", "checkout", "--", "a.rs"],
    );
    assert_eq!(std::fs::read(root.join("a.rs")).unwrap(), b"a\r\n");
    let config = root.join("system-config");
    std::fs::write(&config, "[core]\n autocrlf = true\n").unwrap();
    // Keep the synthetic system config out of the untracked diff.
    git(&root, &["add", "system-config"]);
    git(
        &root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Config fixture",
        ],
    );
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "system_autocrlf_checkout_is_clean",
            "--nocapture",
        ])
        .env("SIGNALS_CRLF_CHILD", &root)
        .env("GIT_CONFIG_SYSTEM", &config)
        .env("GIT_CONFIG_NOSYSTEM", "0")
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn filter_configuration_is_scanned_once_per_diff() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(top) = std::env::var_os("SIGNALS_SCAN_CHILD") {
        assert_eq!(
            read_diff(Path::new(&top), Some("HEAD"))
                .unwrap()
                .files
                .len(),
            20
        );
        return;
    }
    // The wrapper must live outside the checkout: production rejects tools in it.
    let root = std::env::temp_dir().join(format!(
        "signals-scan-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    let top = root.join("repo");
    let bin = root.join("bin");
    std::fs::create_dir_all(&top).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    git(&top, &["init", "--quiet"]);
    for i in 0..20 {
        std::fs::write(top.join(format!("{i}.rs")), "a\n").unwrap();
    }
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
            "--quiet",
            "-m",
            "Fixture",
        ],
    );
    std::fs::write(top.join(".git/info/attributes"), "*.rs text\n").unwrap();
    for i in 0..20 {
        std::fs::write(top.join(format!("{i}.rs")), "a\r\n").unwrap();
    }
    git(&top, &["add", "--", "*.rs"]);
    let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join("git"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let scans = root.join("scans");
    let hashes = root.join("hashes");
    let quote = |p: &Path| format!("'{}'", p.to_str().unwrap().replace('\'', "'\\''"));
    let wrapper = bin.join("git");
    std::fs::write(&wrapper, format!(
        "#!/bin/sh\ncase \" $* \" in *\" --get-regexp \"*) printf x >> {} ;; esac\ncase \" $* \" in *\" hash-object \"*) printf x >> {} ;; esac\nexec {} \"$@\"\n",
        quote(&scans), quote(&hashes), quote(&real_git)
    )).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "filter_configuration_is_scanned_once_per_diff",
            "--nocapture",
        ])
        .env("SIGNALS_SCAN_CHILD", &top)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(scans).unwrap().len(), 1);
    assert_eq!(std::fs::read(hashes).unwrap().len(), 1);
    std::fs::remove_dir_all(root).unwrap();
}
