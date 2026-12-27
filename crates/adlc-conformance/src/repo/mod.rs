#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

pub mod command;
pub use command::{COMMAND_TIMEOUT, output as run_command};

pub fn write_executable(path: &Path, contents: &str, mode: u32) {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::process::Stdio;

        // A concurrent spawn can inherit a writer until exec and cause ETXTBSY on Linux.
        // Keep the executable's write fd in a child and wait for it to close before use.
        let mut child = Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod \"$2\" \"$1\"", "sh"])
            .arg(path)
            .arg(format!("{mode:o}"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(contents.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        std::fs::write(path, contents).unwrap();
    }
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub fn chain_objects<T>(repo: &Path, chain: &[(String, T)]) -> Vec<String> {
    chain
        .iter()
        .flat_map(|(commit, _)| {
            [
                commit.clone(),
                git(repo, &["rev-parse", &format!("{commit}^{{tree}}")]),
                git(repo, &["rev-parse", &format!("{commit}:statement.json")]),
            ]
        })
        .collect()
}

pub fn assert_batch_trace_phases(trace: &Path, expected: &[String], phases: usize) {
    let mut requests = std::collections::BTreeSet::new();
    let mut batches = 0;
    let mut closed = 0;
    for line in std::fs::read_to_string(trace).unwrap().lines() {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        if event["event"] == "adlc_batch_request" {
            let oid = event["oid"].as_str().unwrap();
            assert!(
                requests.insert(oid.to_string()),
                "repeated batch request for {oid}"
            );
        }
        if event["event"] != "start" {
            if event["event"] == "adlc_batch_closed" {
                assert_eq!(event["reaped"], true, "batch child must be reaped");
                assert_eq!(
                    event["success"], true,
                    "successful requests must shut down Git gracefully"
                );
                closed += 1;
            }
            continue;
        }
        let args: Vec<_> = event["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        if args.ends_with(&["cat-file", "--batch-command"]) {
            batches += 1;
        }
        let oid = match args.as_slice() {
            [.., "cat-file", "commit", oid]
            | [.., "ls-tree", "-z", oid]
            | [.., "show", "-s", "--format=%B", oid] => Some(*oid),
            [.., "show", path] => path.strip_suffix(":statement.json"),
            _ => None,
        };
        assert!(
            !oid.is_some_and(|oid| expected.iter().any(|s| s == oid)),
            "per-object chain read: {args:?}"
        );
    }
    assert_eq!(
        batches, phases,
        "each repository and read phase must start one cat-file --batch-command"
    );
    assert_eq!(
        closed, batches,
        "every batch must close before the request returns"
    );
    for oid in expected {
        assert!(requests.contains(oid), "missing batch request for {oid}");
    }
}

pub struct Repo(pub PathBuf);
impl Default for Repo {
    fn default() -> Self {
        Self::new()
    }
}
impl Repo {
    /// A new, empty folder that this `Repo` removes in Drop.
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    fn folder() -> Self {
        // scratch: allow: Repo removes this folder in Drop, also on Windows.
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
        Self(path)
    }
    pub fn empty() -> Self {
        let repo = Self::folder();
        git(&repo.0, &["init", "--quiet", "--initial-branch=main"]);
        // The same settings as one `git config <key> <value>` for each key, written in one
        // step: each git start costs a lot on Windows.
        let config = repo.0.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str(concat!(
            "[user]\n\tname = Test Author\n\temail = author@example.org\n",
            "[commit]\n\tgpgsign = false\n",
            "[core]\n\tautocrlf = false\n",
            "[maintenance]\n\tauto = false\n",
            "[gc]\n\tauto = 0\n",
        ));
        std::fs::write(&config, text).unwrap();
        repo
    }
    pub fn new() -> Self {
        let repo = Self::empty();
        repo.commit("base.txt", "base\n");
        repo
    }
    /// A copy of this repository, with its work tree and `.git` folder, in a new folder. It
    /// holds the same commits, refs and config, and it starts no git process. Only regular
    /// files and folders are copied; a symbolic link panics.
    pub fn copy(&self) -> Self {
        fn copy_folder(from: &Path, to: &Path) {
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let kind = entry.file_type().unwrap();
                let target = to.join(entry.file_name());
                if kind.is_dir() {
                    std::fs::create_dir(&target).unwrap();
                    copy_folder(&entry.path(), &target);
                } else {
                    assert!(kind.is_file(), "cannot copy {:?}", entry.path());
                    std::fs::copy(entry.path(), &target).unwrap();
                }
            }
        }
        let repo = Self::folder();
        copy_folder(&self.0, &repo.0);
        repo
    }
    pub fn commit(&self, file: &str, text: &str) -> String {
        std::fs::write(self.0.join(file), text).unwrap();
        git(&self.0, &["add", "--", file]);
        let message = if file.starts_with(".adlc/changes/") {
            "chore(plan): test change"
        } else {
            "test change"
        };
        git(
            &self.0,
            &["commit", "--quiet", "--no-gpg-sign", "-m", message],
        );
        self.head()
    }
    /// The commit id of `HEAD`. A commit writes its branch as a loose ref, so the id is
    /// read from the file without a git start. Any other layout asks git.
    pub fn head(&self) -> String {
        let git_dir = self.0.join(".git");
        let head = std::fs::read_to_string(git_dir.join("HEAD")).unwrap_or_default();
        let id = match head.trim_end().strip_prefix("ref: ") {
            Some(branch) => std::fs::read_to_string(git_dir.join(branch)).unwrap_or_default(),
            None => head,
        };
        let id = id.trim_end();
        if matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()) {
            id.to_string()
        } else {
            git(&self.0, &["rev-parse", "HEAD"])
        }
    }
    pub fn bare(&self) -> PathBuf {
        let remote = self.0.join(".git/remote.git");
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
        // A clone of origin has a local ref of origin's default branch; `start` takes the run
        // base from it. Here origin is new, so the ref names HEAD, which keeps HEAD as the base.
        if output(&self.0, &["rev-parse", "--verify", "-q", "HEAD"], b"")
            .status
            .success()
        {
            git(&self.0, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        }
        // With an origin, `main` is the default branch, and `start` there would hand new work off to
        // a worktree. Fixture runs start in place, so turn the hand-off off for the repository.
        let config = self.0.join(".adlc/config.json");
        if !config.exists() {
            std::fs::create_dir_all(self.0.join(".adlc")).unwrap();
            std::fs::write(&config, r#"{"worktree":{"mode":"off"}}"#).unwrap();
            let exclude = self.0.join(".git/info/exclude");
            let mut text = std::fs::read_to_string(&exclude).unwrap_or_default();
            text.push_str("\n.adlc/config.json\n");
            std::fs::write(exclude, text).unwrap();
        }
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
        {
            writable(&self.0);
            // A git batch child may still hold a file in the folder when this test returns.
            // The folder name is unique, so leave it for the runner's cleanup instead.
            let _ = std::fs::remove_dir_all(&self.0);
        }
        #[cfg(not(windows))]
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
pub fn output(repo: &Path, args: &[&str], input: &[u8]) -> std::process::Output {
    let keyring = if std::env::var_os("ADLC_SIGNING_TEST").is_some() {
        PathBuf::from(std::env::var_os("GNUPGHOME").expect("isolated keyring"))
    } else {
        repo.join("isolated-keyring")
    };
    let mut command = crate::test_env::git();
    command
        .current_dir(repo)
        .env("HOME", repo)
        .env("USERPROFILE", repo)
        .env("GNUPGHOME", &keyring)
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args);
    run_command(&mut command, input, COMMAND_TIMEOUT).unwrap_or_else(|error| panic!("{error}"))
}

/// The keyring folder as `GNUPGHOME` names it. Git for Windows runs its own gpg, which
/// reads `C:\...` as a relative path and needs `/c/...`. Every gpg of a test must
/// see the same folder, or a gpg finds no keyring and starts a second agent.
fn gnupg_home(keyring: &Path) -> std::ffi::OsString {
    #[cfg(windows)]
    {
        let text = keyring.to_str().expect("a UTF-8 temporary folder");
        if let Some((drive, rest)) = text.split_once(':') {
            return format!("/{}{}", drive.to_ascii_lowercase(), rest.replace('\\', "/")).into();
        }
    }
    keyring.as_os_str().to_owned()
}

/// The isolated child's keyring folder as a path of this system.
pub const KEYRING_FOLDER: &str = "ADLC_TEST_KEYRING";

/// Re-exec a signing test with an isolated environment for library-spawned git
/// children too. Never mutate process-wide environment in parallel Rust tests.
pub fn isolated(name: &str) -> bool {
    if std::env::var("ADLC_SIGNING_TEST").as_deref() == Ok(name) {
        return false;
    }
    let home = Repo::empty();
    // A short path also works with Unix-domain gpg-agent sockets on macOS.
    // scratch: allow: a short path for gpg-agent sockets; removed below.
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
    let mut child = Command::new(std::env::current_exe().unwrap());
    // Existing signed core scenarios finish at certification, without a host.
    let settings = home.0.join("held-settings.json");
    std::fs::write(&settings, r#"{"pullRequest":{"hold":true}}"#).unwrap();
    // The outer test's ignore attribute governs normal runs. If explicitly
    // selected, it must run in the child too, rather than passing by skipping.
    child
        .args(["--exact", name, "--nocapture", "--include-ignored"])
        .env("ADLC_SIGNING_TEST", name)
        .env("ADLC_NEXT_SETTINGS", &settings)
        .env("HOME", &home.0)
        .env("USERPROFILE", &home.0)
        .env("GNUPGHOME", gnupg_home(&keyring))
        .env(KEYRING_FOLDER, &keyring)
        .env("GIT_CONFIG_GLOBAL", home.0.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("SSH_AUTH_SOCK")
        .env(crate::test_env::GIT_CONFIG_FROM_PARENT, "1")
        .env_remove("GPG_AGENT_INFO");
    let result = run_command(&mut child, &[], command::ISOLATED_TIMEOUT);
    let cleanup = run_command(
        Command::new("gpgconf")
            .env("HOME", &home.0)
            .env("USERPROFILE", &home.0)
            .env("GNUPGHOME", gnupg_home(&keyring))
            .args(["--kill", "gpg-agent"]),
        &[],
        COMMAND_TIMEOUT,
    );
    let output = result.unwrap_or_else(|error| {
        let _ = std::fs::remove_dir_all(&keyring);
        panic!("{error}");
    });
    if let Err(error) = cleanup
        && error.kind() == std::io::ErrorKind::TimedOut
    {
        let _ = std::fs::remove_dir_all(&keyring);
        panic!("{error}");
    }
    std::fs::remove_dir_all(keyring).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if crate::test_env::child_skipped(&output) {
        // The child printed why it skipped.
        eprint!("{stderr}");
        return true;
    }
    assert!(
        output.status.success()
            && stdout.contains("running 1 test")
            && stdout.contains("1 passed;"),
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

// Client tracing counts even redundant pushes without executing destination hooks.
pub fn trace_publication(name: &str) -> bool {
    if std::env::var_os("ADLC_PUSH_TRACE").is_some() {
        return false;
    }
    let scratch = Repo::empty();
    let trace = scratch.0.join("publication.jsonl");
    let output = run_command(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("ADLC_PUSH_TRACE", &trace)
            .env("GIT_TRACE2_EVENT", &trace),
        &[],
        command::ISOLATED_TIMEOUT,
    )
    .unwrap();
    if crate::test_env::child_skipped(&output) {
        // The child printed why it skipped. Inside an isolated signing child, end that child as
        // skipped too, so its parent reads the skip.
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        if std::env::var_os("ADLC_SIGNING_TEST").is_some() {
            crate::test_env::end_skipped_child();
        }
        return true;
    }
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    crate::test_env::assert_ran_one_test(&output);
    true
}

pub fn publication_push_count() -> usize {
    std::fs::read_to_string(std::env::var_os("ADLC_PUSH_TRACE").unwrap())
        .unwrap()
        .lines()
        .filter(|line| {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            event["event"] == "cmd_name" && event["name"] == "push"
        })
        .count()
}
