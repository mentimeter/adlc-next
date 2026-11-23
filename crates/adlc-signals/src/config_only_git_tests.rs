use crate::{config_only_between, config_only_diff, diff_between};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

const RUN: &str = "RUN-123";

struct Repo(PathBuf);

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "adlc-config-only-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        let repo = Self(path);
        repo.git(&["init", "--quiet"], None);
        repo
    }

    fn git(&self, args: &[&str], input: Option<&str>) -> String {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let mut child = command
            .current_dir(&self.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.test")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.test")
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn set(&self, path: &str, mode: &str, content: &str) {
        let oid = self.git(&["hash-object", "-w", "--stdin"], Some(content));
        self.set_oid(path, mode, &oid);
    }

    fn set_oid(&self, path: &str, mode: &str, oid: &str) {
        self.git(
            &["update-index", "--add", "--cacheinfo", mode, oid, path],
            None,
        );
    }

    fn remove(&self, path: &str) {
        self.git(&["update-index", "--force-remove", "--", path], None);
    }

    fn commit(&self) -> String {
        let tree = self.git(&["write-tree"], None);
        self.git(
            &["-c", "commit.gpgsign=false", "commit-tree", &tree],
            Some("fixture\n"),
        )
    }

    fn top(&self) -> &Path {
        &self.0
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn checks_regular_configs_and_nested_run_data_in_both_trees() {
    let repo = Repo::new();
    repo.set(".gitignore", "100644", "old\n");
    repo.set(".adlc/changes/RUN-123/spec.md", "100644", "old\n");
    let base = repo.commit();
    repo.remove(".gitignore");
    repo.set("biome.json", "100644", "{}\n");
    repo.set(".adlc/changes/RUN-123/spec.md", "100644", "new\n");
    repo.set(".adlc/config.json", "100644", "{}\n");
    let head = repo.commit();
    assert!(config_only_between(repo.top(), &base, &head, RUN).unwrap());
    assert!(config_only_between(repo.top(), &head, &base, RUN).unwrap());
}

#[test]
fn rejects_a_tree_at_a_changed_config_path() {
    let repo = Repo::new();
    repo.set("biome.json", "100644", "{}\n");
    let base = repo.commit();
    let empty = repo.git(&["mktree"], Some(""));
    let tree = repo.git(
        &["mktree"],
        Some(&format!("040000 tree {empty}\tbiome.json\n")),
    );
    let head = repo.git(
        &["-c", "commit.gpgsign=false", "commit-tree", &tree],
        Some("fixture\n"),
    );
    assert!(!config_only_between(repo.top(), &base, &head, RUN).unwrap());
}

#[test]
fn rejects_same_mode_executable_and_symlink_changes() {
    for mode in ["100755", "120000"] {
        for path in [".gitignore", ".adlc/changes/RUN-123/spec.md"] {
            let repo = Repo::new();
            repo.set("biome.json", "100644", "old\n");
            repo.set(path, mode, "old\n");
            let base = repo.commit();
            repo.set("biome.json", "100644", "new\n");
            repo.set(path, mode, "new\n");
            let head = repo.commit();
            let diff = diff_between(repo.top(), &base, &head).unwrap();
            assert!(config_only_diff(&diff, RUN), "{mode} {path}");
            assert!(
                !config_only_between(repo.top(), &base, &head, RUN).unwrap(),
                "{mode} {path}"
            );
        }
    }
}

#[test]
fn rejects_nonregular_additions_and_deletions() {
    for mode in ["100755", "120000"] {
        for path in [".gitignore", ".adlc/changes/RUN-123/spec.md"] {
            let repo = Repo::new();
            repo.set("biome.json", "100644", "old\n");
            repo.set(path, mode, "old\n");
            let base = repo.commit();
            repo.set("biome.json", "100644", "new\n");
            repo.remove(path);
            let head = repo.commit();
            assert!(
                !config_only_between(repo.top(), &base, &head, RUN).unwrap(),
                "{mode} {path}"
            );
            assert!(
                !config_only_between(repo.top(), &head, &base, RUN).unwrap(),
                "{mode} {path}"
            );
        }
    }
}

#[test]
fn rejects_gitlinks_and_unknown_nested_run_paths() {
    let repo = Repo::new();
    let target = repo.commit();
    repo.set("biome.json", "100644", "old\n");
    let base = repo.commit();
    repo.set("biome.json", "100644", "new\n");
    repo.set_oid(".gitignore", "160000", &target);
    let head = repo.commit();
    assert!(!config_only_between(repo.top(), &base, &head, RUN).unwrap());

    repo.remove(".gitignore");
    repo.set(".adlc/changes/RUN-123/output/spec.md", "100644", "data\n");
    let head = repo.commit();
    assert!(!config_only_between(repo.top(), &base, &head, RUN).unwrap());
}

#[test]
fn run_data_exemption_requires_safe_trees() {
    for mode in ["120000", "160000"] {
        let repo = Repo::new();
        let target = repo.commit();
        repo.set("biome.json", "100644", "old\n");
        repo.set(".adlc/changes/RUN-123/spec.md", "100644", "old\n");
        if mode == "120000" {
            repo.set("innocent-link", mode, "folder/.ADLC. /target");
        } else {
            repo.set_oid("unrelated-submodule", mode, &target);
        }
        let base = repo.commit();
        repo.set("biome.json", "100644", "new\n");
        repo.set(".adlc/changes/RUN-123/spec.md", "100644", "new\n");
        let head = repo.commit();
        let diff = diff_between(repo.top(), &base, &head).unwrap();
        assert!(config_only_diff(&diff, RUN), "{mode}");
        assert!(!adlc_evidence::run_data::allows_run_data_exemption(repo.top(), &base).unwrap());
        assert!(!adlc_evidence::run_data::allows_run_data_exemption(repo.top(), &head).unwrap());
        assert!(
            !config_only_between(repo.top(), &base, &head, RUN).unwrap(),
            "{mode}"
        );
        repo.set("biome.json", "100644", "third\n");
        let config_only_head = repo.commit();
        assert!(config_only_between(repo.top(), &head, &config_only_head, RUN).unwrap());
    }
}

#[test]
fn invalid_revisions_fail_closed() {
    let repo = Repo::new();
    let head = repo.commit();
    assert!(config_only_between(repo.top(), "--help", &head, RUN).is_err());
    assert!(config_only_between(repo.top(), &head, "missing-revision", RUN).is_err());
}
