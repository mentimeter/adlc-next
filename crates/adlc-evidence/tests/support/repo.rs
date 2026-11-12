#![allow(dead_code)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

/// MSYS gpg treats a backslashed Windows GNUPGHOME as relative. Keep the
/// native PathBuf for filesystem operations, and normalize only the env value.
pub fn gpg_home_path(path: &Path) -> std::ffi::OsString {
    if cfg!(windows) {
        path.to_string_lossy().replace('\\', "/").into()
    } else {
        path.as_os_str().to_owned()
    }
}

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
            ("user.email", "author@example.org"),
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
    let keyring = if std::env::var_os("ADLC_SIGNING_TEST").is_some() {
        PathBuf::from(std::env::var_os("GNUPGHOME").expect("isolated keyring"))
    } else {
        repo.join("isolated-keyring")
    };
    let mut child = Command::new("git")
        .current_dir(repo)
        .env("HOME", repo)
        .env("GNUPGHOME", gpg_home_path(&keyring))
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// Re-exec a signing test with an isolated environment for library-spawned git
/// children too. Never mutate process-wide environment in parallel Rust tests.
pub fn isolated(name: &str) -> bool {
    if std::env::var("ADLC_SIGNING_TEST").as_deref() == Ok(name) {
        return false;
    }
    let home = Repo::empty();
    // A short path also works with Unix-domain gpg-agent sockets on macOS.
    let keyring = std::env::temp_dir().join(format!(
        "sg-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&keyring).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&keyring, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Use the same absolute spelling for generation, git signing/verification
    // in the isolated child, and gpgconf cleanup. The short socket path stays put.
    let gpg_home = gpg_home_path(&keyring);
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_SIGNING_TEST", name)
        .env("HOME", &home.0)
        .env("GNUPGHOME", &gpg_home)
        .env("GIT_CONFIG_GLOBAL", home.0.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("SSH_AUTH_SOCK")
        .env_remove("GPG_AGENT_INFO")
        .output()
        .unwrap();
    let _ = Command::new("gpgconf")
        .env("HOME", &home.0)
        .env("GNUPGHOME", &gpg_home)
        .args(["--kill", "gpg-agent"])
        .output();
    std::fs::remove_dir_all(keyring).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("running 1 test"),
        "isolated signing test {name} failed or ran no test\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    // Keep tool-missing skip messages visible even though stdout is captured.
    eprint!("{stderr}");
    true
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
