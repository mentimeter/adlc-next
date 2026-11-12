#![allow(dead_code)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);
pub struct Repo(pub PathBuf);
impl Repo {
    pub fn empty() -> Self {
        let path = std::env::temp_dir().join(format!(
            "adlc-evidence-{}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let repo = Self(path);
        git(&repo.0, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("user.name", "Test Author"),
            ("user.email", "author@example.test"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&repo.0, &["config", key, value]);
        }
        repo
    }
    pub fn new() -> Self {
        let repo = Self::empty();
        repo.commit("base.txt", "base\n");
        repo
    }
    pub fn commit(&self, file: &str, text: &str) -> String {
        std::fs::write(self.0.join(file), text).unwrap();
        git(&self.0, &["add", "--", file]);
        git(
            &self.0,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "test change"],
        );
        git(&self.0, &["rev-parse", "HEAD"])
    }
    pub fn bare(&self) -> PathBuf {
        let remote = self.0.join("remote.git");
        git(
            &self.0,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ],
        );
        git(
            &self.0,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        remote
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        #[cfg(windows)]
        fn writable(path: &Path) {
            for entry in std::fs::read_dir(path).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    writable(&p);
                }
                let mut permissions = p.metadata().unwrap().permissions();
                if permissions.readonly() {
                    // Windows-only: clear FILE_ATTRIBUTE_READONLY for cleanup.
                    // This does not broaden Unix permission bits.
                    #[allow(clippy::permissions_set_readonly_false)]
                    permissions.set_readonly(false);
                    std::fs::set_permissions(&p, permissions).unwrap();
                }
            }
        }
        #[cfg(windows)]
        writable(&self.0);
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
pub fn output(repo: &Path, args: &[&str], input: &[u8]) -> std::process::Output {
    let mut child = Command::new("git")
        .current_dir(repo)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}
pub fn git_bytes(repo: &Path, args: &[&str], input: &[u8]) -> Vec<u8> {
    let out = output(repo, args, input);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
pub fn git(repo: &Path, args: &[&str]) -> String {
    String::from_utf8(git_bytes(repo, args, &[]))
        .unwrap()
        .trim()
        .to_string()
}
