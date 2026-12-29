use adlc_evidence::*;

pub use adlc_conformance::{repo, template};

pub const ID: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

pub fn subject(repo: &std::path::Path, head: &str, base: Option<&str>) -> Result<Digest, Error> {
    adlc_evidence::subject(repo, head, base.map(|base| Change { base, run: ID }))
}

pub struct Host(pub &'static str);
impl HostVerifier for Host {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Ok(HostVerification {
            sha: sha.into(),
            verified: true,
            reason: "valid".into(),
            committer_email: self.0.into(),
        })
    }
}

/// Gives statement commits a synthetic `gpgsig` header and moves a ref to each signed commit.
///
/// It keeps three git processes open for one chain: one reads commits, one writes the signed commits
/// and one moves the ref. A git process for each statement would cost three process starts for each
/// one. Each git runs in the repository with the same isolated setup as [`repo::output`].
#[allow(dead_code)] // Not every test binary signs a chain.
pub struct Resigner {
    staged: std::path::PathBuf,
    read: Batch,
    write: Batch,
    refs: Batch,
}

/// A git process that reads requests on its standard input and answers on its standard output.
#[allow(dead_code)] // Not every test binary signs a chain.
struct Batch {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    output: std::io::BufReader<std::process::ChildStdout>,
}

#[allow(dead_code)]
impl Batch {
    fn start(repo: &std::path::Path, args: &[&str]) -> Self {
        let keyring = if std::env::var_os("ADLC_SIGNING_TEST").is_some() {
            std::path::PathBuf::from(std::env::var_os("GNUPGHOME").expect("isolated keyring"))
        } else {
            repo.join("isolated-keyring")
        };
        let mut child = adlc_conformance::test_env::git()
            .current_dir(repo)
            .env("HOME", repo)
            .env("USERPROFILE", repo)
            .env("GNUPGHOME", &keyring)
            .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("Cannot start git {args:?}: {error}."));
        let input = child.stdin.take();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }

    fn send(&mut self, line: &str) {
        use std::io::Write;
        let input = self.input.as_mut().unwrap();
        input
            .write_all(line.as_bytes())
            .and_then(|()| input.flush())
            .unwrap_or_else(|error| panic!("Cannot send {line:?} to git: {error}."));
    }

    fn line(&mut self) -> String {
        use std::io::BufRead;
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(line.ends_with('\n'), "git ended without an answer.");
        line.trim_end().to_string()
    }
}

#[allow(dead_code)]
impl Resigner {
    pub fn new(repo: &std::path::Path) -> Self {
        Self {
            staged: repo.join(".git/synthetic-signed-commit"),
            read: Batch::start(repo, &["cat-file", "--batch"]),
            write: Batch::start(
                repo,
                &["hash-object", "-t", "commit", "-w", "--stdin-paths"],
            ),
            refs: Batch::start(repo, &["update-ref", "--stdin"]),
        }
    }

    /// Writes `commit` again with a synthetic signature, and moves `reference` to the new commit.
    pub fn sign(&mut self, commit: &str, reference: &str) {
        self.sign_commit(commit, reference);
    }

    /// Like [`Self::sign`], and returns the signed commit id.
    pub fn sign_commit(&mut self, commit: &str, reference: &str) -> String {
        use std::io::Read;
        self.read.send(&format!("{commit}\n"));
        let header = self.read.line();
        let size: usize = match header.split(' ').collect::<Vec<_>>().as_slice() {
            [_, "commit", size] => size.parse().unwrap(),
            _ => panic!("git cat-file did not find commit {commit}: {header}"),
        };
        let mut raw = vec![0; size + 1];
        self.read.output.read_exact(&mut raw).unwrap();
        raw.pop();
        let raw =
            String::from_utf8(raw)
                .unwrap()
                .replacen("\n\n", "\ngpgsig synthetic-signature\n\n", 1);
        std::fs::write(&self.staged, raw).unwrap();
        let path = self.staged.to_string_lossy().into_owned();
        self.write.send(&format!("{path}\n"));
        let signed = self.write.line();
        self.refs
            .send(&format!("start\nupdate {reference} {signed}\ncommit\n"));
        assert_eq!(self.refs.line(), "start: ok");
        assert_eq!(self.refs.line(), "commit: ok");
        signed
    }
}

impl Drop for Resigner {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.staged);
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        // Closing standard input ends the git process.
        drop(self.input.take());
        let status = self.child.wait().unwrap();
        assert!(
            status.success() || std::thread::panicking(),
            "git failed: {status}"
        );
    }
}
