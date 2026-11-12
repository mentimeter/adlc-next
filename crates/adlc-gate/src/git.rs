//! Git object reads run in a disposable bare view, without repository config.
use adlc_evidence::Error;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

pub trait GitRead {
    fn repo(&self) -> &Path;
    fn certificate(&self, view: &Path, id: &str) -> Result<(), Error> {
        let reference = format!("refs/adlc/cert/{id}");
        let sha = resolve(self.repo(), &reference)?;
        run(view, &["update-ref", &reference, &sha], &[])?;
        Ok(())
    }
}
pub struct SafeGit(pub PathBuf);
impl GitRead for SafeGit {
    fn repo(&self) -> &Path {
        &self.0
    }
}

pub(crate) fn error(message: impl Into<String>) -> Error {
    Error { message:message.into(), next:"Fetch the base, head and certificate objects, fix the trusted base settings, then retry verify.".into() }
}

fn command(top: &Path) -> Command {
    // Resolve only absolute PATH entries outside the change. Relative PATH
    // entries and executable shims in the pull request are never candidates.
    let canonical = top.canonicalize().unwrap_or_else(|_| top.into());
    let executable = if cfg!(windows) {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .filter_map(|p| {
                p.join(if cfg!(windows) { "git.exe" } else { "git" })
                    .canonicalize()
                    .ok()
            })
            .find(|p| !p.starts_with(&canonical) && p.is_file())
            .unwrap_or_else(|| PathBuf::from("git.exe"))
    } else {
        PathBuf::from("/usr/bin/git")
    };
    let mut cmd = Command::new(executable);
    cmd.env_clear()
        .current_dir(top)
        .env(
            "PATH",
            if cfg!(windows) {
                std::env::var_os("PATH").unwrap_or_default()
            } else {
                "/usr/bin:/bin".into()
            },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "diff.external=",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
        ]);
    if let Some(trace) = std::env::var_os("GIT_TRACE2_EVENT") {
        cmd.env("GIT_TRACE2_EVENT", trace);
    }
    cmd
}
pub(crate) fn run(top: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
    let mut child = command(top)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| error("Cannot run git; install git and retry verify."))?;
    let written = child.stdin.take().expect("piped stdin").write_all(input);
    let out = child
        .wait_with_output()
        .map_err(|_| error("Cannot read git's result."))?;
    if !out.status.success() || written.is_err() {
        return Err(error(format!(
            "Cannot read git objects ({}).",
            args.first().copied().unwrap_or("git")
        )));
    }
    Ok(out.stdout)
}
pub(crate) fn text(top: &Path, args: &[&str]) -> Result<String, Error> {
    String::from_utf8(run(top, args, &[])?)
        .map(|s| s.trim().into())
        .map_err(|_| error("Git returned non-UTF-8 data."))
}
pub(crate) fn resolve(top: &Path, reference: &str) -> Result<String, Error> {
    text(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )
}

pub(crate) struct View {
    pub path: PathBuf,
    pub base: String,
    pub head: String,
}
impl View {
    pub fn new(top: &Path, base: &str, head: &str) -> Result<Self, Error> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let base = resolve(top, base)?;
        let head = resolve(top, head)?;
        let common = text(
            top,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let path = std::env::temp_dir().join(format!(
            "adlc-gate-{}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir(&path).map_err(|_| {
            error("Cannot create the isolated git view; check temporary-directory permissions.")
        })?;
        let view = Self { path, base, head };
        run(&view.path, &["init", "--bare", "--quiet"], &[])?;
        // Only the object database is shared. No config, attributes, hooks,
        // index, grafts, replace refs or files from the change are shared.
        let objects = PathBuf::from(common).join("objects");
        if objects.to_string_lossy().contains(['\n', '\r']) {
            return Err(error(
                "Unsupported object-directory path; move the clone and retry.",
            ));
        }
        std::fs::write(
            view.path.join("objects/info/alternates"),
            format!("{}\n", objects.display()),
        )
        .map_err(|_| error("Cannot connect the isolated object database."))?;
        Ok(view)
    }
}
impl Drop for View {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn file(top: &Path, commit: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    // ls-tree distinguishes absent files from missing/corrupt objects.
    let entry = run(top, &["ls-tree", "-z", commit, "--", path], &[])?;
    if entry.is_empty() {
        return Ok(None);
    }
    if !entry.starts_with(b"100644 blob ") && !entry.starts_with(b"100755 blob ") {
        return Err(error(
            "Expected a regular data file; remove the symlink or submodule.",
        ));
    }
    Ok(Some(run(
        top,
        &["cat-file", "blob", &format!("{commit}:{path}")],
        &[],
    )?))
}

/// CLI transport. Fetch runs in the clean view, never with clone-local helpers.
pub struct FetchingGit {
    pub top: PathBuf,
    pub remote: String,
    pub token: Option<String>,
}
impl GitRead for FetchingGit {
    fn repo(&self) -> &Path {
        &self.top
    }
    fn certificate(&self, view: &Path, id: &str) -> Result<(), Error> {
        if !self
            .remote
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || self.remote.is_empty()
        {
            return Err(error("Use a remote name such as origin, then retry."));
        }
        let key = format!("remote.{}.url", self.remote);
        let configured = text(&self.top, &["config", "--local", "--get", &key]);
        // Offline/local repositories can already hold the required cert ref.
        let url = match configured {
            Ok(url) => url,
            Err(_) => return SafeGit(self.top.clone()).certificate(view, id),
        };
        let url = url
            .strip_prefix("git@github.com:")
            .map(|p| format!("https://github.com/{p}"))
            .unwrap_or(url);
        let rest=url.strip_prefix("https://").ok_or_else(||error("Set the certificate remote to a GitHub HTTPS URL; remote helpers and local transports are refused."))?;
        if !rest.starts_with("github.com/")
            || !rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
            || rest
                .split('/')
                .skip(1)
                .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(error(
                "Use a github.com HTTPS remote for certificate fetches.",
            ));
        }
        let reference = format!("refs/adlc/cert/{id}");
        let mut cmd = command(view);
        cmd.args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "credential.helper=",
            "-c",
            "http.followRedirects=false",
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            &url,
            &format!("+{reference}:{reference}"),
        ]);
        if let Some(token) = &self.token {
            if token.bytes().any(|b| b.is_ascii_control()) {
                return Err(error(
                    "Set GITHUB_TOKEN without control characters and retry.",
                ));
            }
            let auth = basic(&format!("x-access-token:{token}"));
            cmd.env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraHeader")
                .env("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {auth}"));
        }
        let out = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| {
                error("Cannot fetch certificate objects; check GitHub access and retry.")
            })?;
        if !out.success() {
            return Err(error(
                "Cannot fetch the certificate ref; publish it and check the job token's contents: read permission.",
            ));
        }
        Ok(())
    }
}
fn basic(text: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for bytes in text.as_bytes().chunks(3) {
        let n = (u32::from(bytes[0]) << 16)
            | (u32::from(*bytes.get(1).unwrap_or(&0)) << 8)
            | u32::from(*bytes.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i > bytes.len() {
                '='
            } else {
                ALPHABET[((n >> shift) & 63) as usize] as char
            });
        }
    }
    out
}
