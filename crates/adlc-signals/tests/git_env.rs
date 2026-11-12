use adlc_signals::read_diff;
use std::{path::Path, process::Command};

fn git(top: &Path, args: &[&str]) {
    let out = Command::new("git")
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
        assert!(
            output.status.success(),
            "{kind}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
