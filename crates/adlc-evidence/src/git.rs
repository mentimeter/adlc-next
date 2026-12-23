use crate::{Digest, Error};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

#[cfg(test)]
thread_local! {
    /// Git starts on this thread: one for each [`output`] call and one for each ref batch.
    pub(crate) static SPAWNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The git subcommand of each start, without `-c` settings and global options.
    static SUBCOMMANDS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The result of `f`, and the git subcommand of each start on this thread while it ran.
#[cfg(test)]
pub(crate) fn started<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let before = SUBCOMMANDS.with_borrow(Vec::len);
    let value = f();
    let names = SUBCOMMANDS.with_borrow(|names| names[before.min(names.len())..].to_vec());
    (value, names)
}

/// Counts a git start that does not run through [`output`], such as a long-lived writer.
#[cfg(test)]
pub(crate) fn note_start(name: &str) {
    SPAWNS.set(SPAWNS.get() + 1);
    SUBCOMMANDS.with_borrow_mut(|names| names.push(name.to_string()));
}

pub(crate) fn output(repo: &Path, args: &[&str], input: &[u8]) -> Result<Output, Error> {
    let object_read = matches!(
        args.first().copied(),
        Some(
            "cat-file"
                | "ls-tree"
                | "show"
                | "show-ref"
                | "for-each-ref"
                | "rev-parse"
                | "merge-base"
                | "diff"
                | "patch-id"
        )
    ) || args.first() == Some(&"-c") && args.contains(&"diff");
    let mut command = if object_read {
        crate::git_read_command(repo)?
    } else if matches!(
        args.first().copied(),
        Some("push" | "ls-remote" | "remote" | "config")
    ) {
        crate::git_publish_command(repo)?
    } else {
        crate::git_write_command(repo)?
    };
    command
        .current_dir(repo)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args);
    if args.contains(&"user.name=adlc-next eval") {
        command
            .env("GIT_AUTHOR_NAME", "adlc-next eval")
            .env("GIT_COMMITTER_NAME", "adlc-next eval")
            .env("GIT_AUTHOR_EMAIL", "eval@adlc-next.invalid")
            .env("GIT_COMMITTER_EMAIL", "eval@adlc-next.invalid");
    }
    if matches!(args.first(), Some(&"push" | &"ls-remote")) {
        command.env("GCM_INTERACTIVE", "never");
    }
    #[cfg(test)]
    {
        SPAWNS.set(SPAWNS.get() + 1);
        let mut rest = args;
        while let [first, tail @ ..] = rest {
            match *first {
                "-c" => rest = tail.get(1..).unwrap_or_default(),
                option if option.starts_with('-') => rest = tail,
                _ => break,
            }
        }
        let name = rest.first().copied().unwrap_or_default().to_string();
        SUBCOMMANDS.with_borrow_mut(|names| names.push(name));
    }
    // Reads honour the request deadline. A write must not stop half done.
    // The runner prefers git's explanation if it exited before reading all input.
    if object_read || args.first() == Some(&"symbolic-ref") && args.contains(&"--quiet") {
        crate::git_output(&mut command, input).map_err(io_error)
    } else {
        crate::git_output_untimed(&mut command, input).map_err(io_error)
    }
}

fn bounded_output(command: &mut Command, deadline: Instant) -> std::io::Result<Output> {
    use std::io::{self, Read};
    use std::sync::mpsc;
    const LIMIT: usize = 64 * 1024;
    let timed_out = || io::Error::from(io::ErrorKind::TimedOut);
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    let mut child = command.stdin(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let (send, receive) = mpsc::channel();
    let result = (|| {
        std::thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.take((LIMIT + 1) as u64).read_to_end(&mut bytes);
            let _ = send.send(read.map(|_| bytes));
        })?;
        let stdout = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| timed_out())??;
        if stdout.len() > LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Git read exceeded its output limit",
            ));
        }
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Output {
                    status,
                    stdout,
                    stderr: vec![],
                });
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timed_out());
            }
            std::thread::sleep(Duration::from_millis(2).min(remaining));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = std::thread::Builder::new().spawn(move || child.wait());
    }
    result
}

fn io_error(e: std::io::Error) -> Error {
    Error::new(
        format!("Cannot run git: {e}."),
        "Check that git is installed and the repository is writable, then retry.",
    )
}

pub(crate) fn commit(repo: &Path, oid: &str) -> Result<Vec<u8>, Error> {
    match crate::memo::maybe_object(repo, oid, "commit") {
        Some(Ok(Some(bytes))) => Ok(bytes),
        Some(Err(error)) => Err(error),
        _ => uncached(repo, &["cat-file", "commit", oid], &[]),
    }
}

pub(crate) fn run(repo: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
    let key = crate::memo::key(repo, args, input);
    if let Some(bytes) = key.as_ref().and_then(crate::memo::get) {
        return Ok(bytes);
    }
    let bytes = uncached(repo, args, input)?;
    if let Some(key) = key {
        crate::memo::insert(key, bytes.clone());
    }
    Ok(bytes)
}

pub(crate) fn uncached(repo: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
    let out = output(repo, args, input)?;
    if !out.status.success() {
        return Err(Error::new(
            format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or(""),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            failure_next(args, out.status.code()),
        ));
    }
    Ok(out.stdout)
}

/// Git exits 129 for an unknown option. `patch-id --verbatim` needs git 2.39.
fn failure_next(args: &[&str], code: Option<i32>) -> &'static str {
    if args == ["patch-id", "--verbatim"] && code == Some(129) {
        "Upgrade git to 2.39 or later, then retry the operation."
    } else {
        "Fix the git error above, then retry the operation."
    }
}

pub(crate) fn text(repo: &Path, args: &[&str], input: &[u8]) -> Result<String, Error> {
    utf8(run(repo, args, input)?)
}

/// Like [`text`] for a read without input whose output depends only on objects that it
/// names by full id. Inside a request, the request's object batch answers it when it can
/// ([`crate::reuse_object_output`]).
fn object_text(repo: &Path, args: &[&str]) -> Result<String, Error> {
    utf8(crate::memo::reuse_object_output(repo, args, || {
        run(repo, args, &[])
    })?)
}

fn utf8(bytes: Vec<u8>) -> Result<String, Error> {
    String::from_utf8(bytes)
        .map(|s| s.trim().to_string())
        .map_err(|e| {
            Error::new(
                format!("Git returned non-UTF-8 data: {e}."),
                "Check the repository's object data, then retry.",
            )
        })
}

pub(crate) fn reference(kind: &str, ticket: &str) -> Result<String, Error> {
    if ticket.is_empty()
        || !ticket
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Error::new(
            "The ticket is not a safe ref component.",
            "Use the ticket id returned by start, then retry.",
        ));
    }
    Ok(format!("refs/adlc/{kind}/{ticket}"))
}

/// The local ref that names origin's default branch, as `start` and the
/// statements read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultBase {
    /// The ref resolves to a commit: `refs/remotes/origin/HEAD`, or else the
    /// only one of `refs/remotes/origin/main` and `refs/remotes/origin/master`.
    Found(&'static str),
    /// No `refs/remotes/origin/HEAD`, and both `main` and `master` exist.
    Ambiguous,
    /// None of these refs names a commit.
    Missing,
}

/// The next action when [`default_base`] cannot name one branch.
pub const SET_HEAD: &str = "Run `git remote set-head origin --auto`";

/// Resolves origin's default branch from local refs only. Every reader of the
/// run base uses this one rule, so `start` and `done` agree on the base.
pub fn default_base(repo: &Path) -> Result<DefaultBase, Error> {
    const HEAD: &str = "refs/remotes/origin/HEAD";
    if resolve(repo, &format!("{HEAD}^{{commit}}"))?.is_some() {
        return Ok(DefaultBase::Found(HEAD));
    }
    let mut found = None;
    for reference in ["refs/remotes/origin/main", "refs/remotes/origin/master"] {
        if resolve(repo, &format!("{reference}^{{commit}}"))?.is_some() {
            if found.is_some() {
                return Ok(DefaultBase::Ambiguous);
            }
            found = Some(reference);
        }
    }
    Ok(found.map_or(DefaultBase::Missing, DefaultBase::Found))
}

/// Resolves `reference`, or `None` when it names nothing. Inside a request, the answer is
/// kept for the rest of the read phase ([`crate::reuse_ref`]).
pub(crate) fn resolve(repo: &Path, reference: &str) -> Result<Option<String>, Error> {
    crate::refs::reuse_ref(repo, reference, || resolve_live(repo, reference))
}

/// Resolves `reference` with git on every call. Use it where a decision must see a ref
/// that another process may move during the request. Inside a request, the read phase's ref
/// batch ([`crate::batched_rev`]) answers a ref that names an object.
pub(crate) fn resolve_live(repo: &Path, reference: &str) -> Result<Option<String>, Error> {
    if let Some(oid) = crate::batched_rev(repo, reference) {
        return Ok(Some(oid));
    }
    let out = output(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            reference,
        ],
        &[],
    )?;
    if out.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        ));
    }
    if out.status.code() == Some(1) {
        return Ok(None);
    }
    Err(Error::new(
        format!(
            "Cannot read ref {reference}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        "Repair the ref or repository, then retry.",
    ))
}

/// Resolves each full ref name in `names` like [`resolve_live`], with one `git for-each-ref`.
/// Each name takes the first ref that git's lookup order finds: the name, then
/// `refs/<name>`, `refs/tags/<name>`, `refs/heads/<name>`, `refs/remotes/<name>` and
/// `refs/remotes/<name>/HEAD`. Like `rev-parse --verify`, `for-each-ref` gives the id of a ref
/// that names a missing object and skips a broken ref. A name that is not a plain full ref
/// name, or a failed listing, reads each name with [`resolve_live`]. Inside a request, the
/// answer for the same names lasts the read phase: a ref change by this thread, a check
/// boundary and the end of the request read again.
pub(crate) fn resolve_live_refs(
    repo: &Path,
    names: &[String],
) -> Result<Vec<Option<String>>, Error> {
    // One listing answers the read phase: it ends at each ref change by this thread
    // (contract §9.2, "Ref reads within a request").
    crate::refs::reuse_listing(repo, names, || read_live_refs(repo, names))
}

/// [`resolve_live_refs`] with a new listing on every call, also inside a request.
pub(crate) fn read_live_refs(repo: &Path, names: &[String]) -> Result<Vec<Option<String>>, Error> {
    let lookup = |name: &str| {
        [
            name.to_string(),
            format!("refs/{name}"),
            format!("refs/tags/{name}"),
            format!("refs/heads/{name}"),
            format!("refs/remotes/{name}"),
            format!("refs/remotes/{name}/HEAD"),
        ]
    };
    let plain = |name: &str| {
        name.strip_prefix("refs/").is_some_and(|rest| {
            !rest.is_empty()
                && !rest.contains("..")
                && !rest.starts_with(['.', '/', '-'])
                && !rest.ends_with('/')
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        })
    };
    let each = || names.iter().map(|name| resolve_live(repo, name)).collect();
    if !names.iter().all(|name| plain(name)) {
        return each();
    }
    {
        let patterns: Vec<String> = names.iter().flat_map(|name| lookup(name)).collect();
        let mut args = vec![
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "--end-of-options",
        ];
        args.extend(patterns.iter().map(String::as_str));
        let out = output(repo, &args, &[])?;
        if !out.status.success() {
            return each();
        }
        let Ok(listing) = String::from_utf8(out.stdout) else {
            return each();
        };
        let mut found = std::collections::HashMap::new();
        for line in listing.lines() {
            match line.split_once(' ') {
                Some((oid, name)) if crate::object_id(oid) => {
                    found.insert(name, oid);
                }
                _ => return each(),
            }
        }
        Ok(names
            .iter()
            .map(|name| {
                lookup(name)
                    .iter()
                    .find_map(|candidate| found.get(candidate.as_str()))
                    .map(|oid| (*oid).to_string())
            })
            .collect())
    }
}

/// Read an exact, current commit ref locally and within the caller's deadline.
pub fn local_commit_ref(
    repo: &Path,
    name: &str,
    deadline: Instant,
) -> Result<Option<String>, Error> {
    let mut command = crate::git_read_command(repo)?;
    command
        .args([
            "for-each-ref",
            "--format=%(refname) %(objecttype) %(objectname)",
            "--",
            name,
        ])
        .stdout(Stdio::piped());
    let out = bounded_output(&mut command, deadline).map_err(io_error)?;
    if !out.status.success() {
        return Err(io_error(std::io::Error::other(
            "Cannot resolve the local ref",
        )));
    }
    let text = std::str::from_utf8(&out.stdout)
        .map_err(|e| io_error(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    Ok(text.lines().find_map(|line| {
        let (actual, oid) = line.split_once(" commit ")?;
        (actual == name).then(|| oid.to_owned())
    }))
}

/// Sets `reference` to `new` when it is at `old`, or when it does not exist for `None`.
/// Inside a request, the request's ref writer makes the update ([`crate::write_batch`]).
/// When that writer gives no full answer, `git update-ref` runs once, so a failed update
/// gives git's own error text.
pub(crate) fn update(
    repo: &Path,
    reference: &str,
    new: &str,
    old: Option<&str>,
) -> Result<(), Error> {
    if batched_update(repo, reference, new, old) {
        return Ok(());
    }
    run(
        repo,
        &["update-ref", reference, new, old.unwrap_or("")],
        &[],
    )?;
    Ok(())
}

/// Whether the request's ref writer set `reference` to `new`. A transaction whose prepare
/// failed changed nothing. One that git prepared but did not confirm is checked with a
/// live read of the ref.
fn batched_update(repo: &Path, reference: &str, new: &str, old: Option<&str>) -> bool {
    if !crate::memo::active() {
        return false;
    }
    let Some(width) = crate::memo::full_width(repo) else {
        return false;
    };
    let full = |oid: &str| oid.len() == width && crate::object_id(oid);
    let plain = reference.starts_with("refs/")
        && reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'));
    if !plain || !full(new) || old.is_some_and(|old| !full(old)) {
        return false;
    }
    // A zero old value means that the ref must not exist, as an empty one does for
    // `git update-ref`.
    let zero = "0".repeat(width);
    let line = format!("update {reference} {new} {}", old.unwrap_or(&zero));
    // The read phase ends when the update starts and again when it ends. The ref batch
    // stays open: git reads each ref again for each name.
    crate::refs::forget();
    let mut prepared = false;
    let done = crate::memo::write_batch(repo, crate::write_batch::Kind::Refs, |writer| {
        let answer = writer.update(&line)?;
        prepared = answer.len() >= 2;
        (answer.len() == 3).then_some(())
    })
    .is_some();
    crate::refs::forget();
    done || prepared && matches!(resolve_live(repo, reference), Ok(Some(oid)) if oid == new)
}

pub(crate) fn blob(repo: &Path, bytes: &[u8]) -> Result<String, Error> {
    let batched = crate::memo::write_batch(repo, crate::write_batch::Kind::Blobs, |writer| {
        writer.blob(bytes)
    });
    match batched {
        Some(blob) => Ok(blob),
        None => text(repo, &["hash-object", "-w", "--stdin"], bytes),
    }
}

/// The tree with `entries`, each a `git mktree -z` entry that ends with a NUL byte.
pub(crate) fn tree(repo: &Path, entries: &[u8]) -> Result<String, Error> {
    // An empty record ends a tree of the batch, so only entries without one go to it.
    let batchable = !entries.is_empty()
        && entries.ends_with(&[0])
        && !entries.starts_with(&[0])
        && !entries.windows(2).any(|pair| pair == [0, 0]);
    let batched = batchable
        .then(|| {
            crate::memo::write_batch(repo, crate::write_batch::Kind::Trees, |writer| {
                writer.tree(entries)
            })
        })
        .flatten();
    match batched {
        Some(tree) => Ok(tree),
        None => text(repo, &["mktree", "-z"], entries),
    }
}

/// Lists untracked changes without clone-local excludes. An untracked ignore
/// file is itself a change, including when its own rules hide it.
pub fn untracked(repo: &Path) -> Result<Vec<String>, Error> {
    crate::GitReader::open(repo)?.untracked()
}

/// A command-line exclude that lists every ignore file that `.gitignore` rules hide. Command-line
/// rules come before the `.gitignore` files, and git matches the name in any case here.
const KEEP_IGNORE_FILES: &str = "--exclude=!.[gG][iI][tT][iI][gG][nN][oO][rR][eE]";

/// Whether `path` is inside a folder named `.gitignore`, in any case.
fn in_ignore_named_folder(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts
        .iter()
        .any(|part| part.eq_ignore_ascii_case(".gitignore"))
}

impl crate::GitReader {
    /// The untracked paths that committed `.gitignore` rules do not hide, and every untracked
    /// `.gitignore` file outside a hidden folder, also one that its own rules hide.
    ///
    /// One `ls-files --others` reads both: a command-line rule keeps each ignore file. That rule
    /// would also open a hidden folder named `.gitignore`. When the listing has a path inside
    /// such a folder, two listings read the paths as before: the visible paths, and the hidden
    /// paths with each hidden folder as one entry.
    pub fn untracked(&self) -> Result<Vec<String>, Error> {
        let one = self.untracked_listing(Some(KEEP_IGNORE_FILES))?;
        if !one.iter().any(|path| in_ignore_named_folder(path)) {
            return Ok(one);
        }
        let mut paths = self.untracked_listing(None)?;
        paths.extend(self.untracked_listing(Some("--ignored"))?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// One `ls-files --others` with `form`: the ignore-file rule, `--ignored` for the hidden
    /// ignore files, or none for the visible paths.
    fn untracked_listing(&self, form: Option<&str>) -> Result<Vec<String>, Error> {
        let ignored = form == Some("--ignored");
        let list = || -> Result<Vec<String>, Error> {
            let mut command = self.command();
            command.args([
                "-c",
                if cfg!(windows) {
                    "core.excludesFile=NUL"
                } else {
                    "core.excludesFile=/dev/null"
                },
                "-c",
                "core.ignoreCase=false",
                "ls-files",
                "--others",
                "-z",
                "--exclude-per-directory=.gitignore",
            ]);
            match form {
                // Git does not read ignore rules inside an ignored directory.
                // Collapse it instead of walking generated trees for ignore files.
                Some("--ignored") => {
                    command.args(["--ignored", "--directory"]);
                }
                Some(rule) => {
                    command.arg(rule);
                }
                None => {}
            }
            let out = crate::git_output(&mut command, &[]).map_err(io_error)?;
            if !out.status.success() {
                return Err(Error::new(
                    "Cannot list untracked files.",
                    "Repair the index and ignore files, then retry done.",
                ));
            }
            untracked_paths(&out.stdout, ignored)
        };
        let mut paths = list()?;
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn untracked_paths(bytes: &[u8], ignored: bool) -> Result<Vec<String>, Error> {
    bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .filter(|p| {
            !ignored
                || p.rsplit(|b| *b == b'/')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(b".gitignore"))
        })
        .map(|p| {
            std::str::from_utf8(p).map(str::to_owned).map_err(|_| {
                Error::new(
                    "Cannot safely list a non-UTF-8 untracked path.",
                    "Rename or remove the path, then retry.",
                )
            })
        })
        .collect()
}

/// Resolves a reference to a commit id. Inside a read scope, a full id that git
/// already resolved to itself is not resolved again: a commit object never changes.
/// A ref's answer is kept for the rest of the read phase, as [`resolve`] keeps it.
pub(crate) fn commit_id(repo: &Path, reference: &str) -> Result<String, Error> {
    if crate::memo::known_commit(repo, reference) {
        return Ok(reference.into());
    }
    let peeled = format!("{reference}^{{commit}}");
    if let Some(Some(commit)) = crate::refs::kept(repo, &peeled) {
        return Ok(commit);
    }
    let commit = object_text(
        repo,
        &["rev-parse", "--verify", "--end-of-options", &peeled],
    )?;
    crate::refs::keep(repo, &peeled, Some(commit.clone()));
    crate::memo::insert_commit(repo, &commit);
    Ok(commit)
}

/// Binds the statement to a commit, its tree and the whitespace-exact merge-base diff.
pub fn subject(
    repo: &Path,
    head: &str,
    change: Option<crate::Change<'_>>,
) -> Result<Digest, Error> {
    let base = change.map(|change| change.base);
    let key = crate::memo::change_subject_key(repo, head, change);
    if let Some(digest) = key.as_ref().and_then(crate::memo::subject) {
        return Ok(digest);
    }
    let commit = commit_id(repo, head)?;
    let tree = object_text(repo, &["rev-parse", &format!("{commit}^{{tree}}")])?;
    let resolved_base = base.map(|base| commit_id(repo, base)).transpose()?;
    let patch_id = if let Some((change, base)) = change.zip(resolved_base.as_deref()) {
        let diff = crate::run_data::commit_diff(repo, &commit, crate::Change { base, ..change })?;
        // `--verbatim` keeps whitespace and still ignores line numbers and file order.
        let id = text(repo, &["patch-id", "--verbatim"], &diff)?;
        id.split_whitespace().next().map(str::to_string)
    } else {
        None
    };
    let digest = Digest {
        git_commit: commit,
        git_tree: tree,
        patch_id,
    };
    if let Some(key) = key {
        crate::memo::insert_subject(key, digest.clone(), resolved_base.as_deref());
    }
    Ok(digest)
}

#[cfg(test)]
#[path = "../tests/support/repo.rs"]
pub(crate) mod fixtures;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn bounded_git_output_stops_at_the_deadline() {
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 30"]).stdout(Stdio::piped());
        let started = Instant::now();
        let error = bounded_output(&mut command, started + Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    fn subject(repo: &Path, head: &str, base: Option<&str>) -> Result<Digest, Error> {
        super::subject(
            repo,
            head,
            base.map(|base| crate::Change {
                base,
                run: "T-synthetic",
            }),
        )
    }

    #[test]
    fn old_git_without_verbatim_patch_id_names_the_upgrade() {
        assert_eq!(
            failure_next(&["patch-id", "--verbatim"], Some(129)),
            "Upgrade git to 2.39 or later, then retry the operation."
        );
        for (args, code) in [
            (&["patch-id", "--verbatim"][..], Some(1)),
            (&["patch-id", "--verbatim"][..], None),
            (&["diff", "--verbatim"][..], Some(129)),
        ] {
            assert_eq!(
                failure_next(args, code),
                "Fix the git error above, then retry the operation."
            );
        }
    }

    #[test]
    fn untracked_ignore_paths_never_use_a_lossy_alias() {
        let bad = b"folder-\xff/.gitignore\0";
        assert!(untracked_paths(bad, false).is_err());
        assert!(untracked_paths(bad, true).is_err());
        assert_eq!(
            untracked_paths(b"ignored-\xff/\0", true).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            untracked_paths("folder-�/.gitignore\0".as_bytes(), true).unwrap(),
            ["folder-�/.gitignore"]
        );
    }

    fn subcommands(f: impl FnOnce()) -> Vec<String> {
        SUBCOMMANDS.with_borrow_mut(Vec::clear);
        f();
        SUBCOMMANDS.take()
    }

    #[test]
    fn subject_resolves_each_commit_once_and_shares_the_change_diff_in_a_scope() {
        let repo = fixtures::Repo::new();
        let base = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let head = repo.commit("code.rs", "fn answer() {}\n");
        let change = crate::Change {
            base: &base,
            run: "T-synthetic",
        };
        let expected = super::subject(&repo.0, &head, Some(change)).unwrap();
        let alone = subcommands(|| {
            super::subject(&repo.0, &head, Some(change)).unwrap();
        });
        assert_eq!(
            alone,
            [
                "rev-parse",
                "rev-parse",
                "rev-parse",
                "merge-base",
                "diff",
                "ls-tree",
                "ls-tree",
                "cat-file",
                "diff",
                "patch-id"
            ],
            "the diff does not resolve the head and base again"
        );
        crate::reuse_object_reads(|| {
            let diff = subcommands(|| {
                crate::run_data::change_diff(&repo.0, &head, change).unwrap();
            });
            // The object batch peels the full head and base ids to commits, and lists the
            // folder of the change's tree with sizes.
            assert_eq!(diff.len(), 5, "{diff:?}");
            let shared = subcommands(|| {
                assert_eq!(
                    super::subject(&repo.0, &head, Some(change)).unwrap(),
                    expected
                );
            });
            assert_eq!(
                shared,
                ["patch-id"],
                "known commits and their diff are reused, and the object batch peels the tree; the patch id is not"
            );
            let live = subcommands(|| {
                crate::run_data::change_diff(&repo.0, "HEAD", change).unwrap();
            });
            assert_eq!(live, ["rev-parse"], "a ref still resolves live");
        });
        let outside = subcommands(|| {
            crate::run_data::change_diff(&repo.0, &head, change).unwrap();
        });
        assert_eq!(outside.len(), 8, "a new request builds the diff again");
    }

    #[test]
    fn commit_ids_are_kept_only_as_git_printed_them() {
        let repo = fixtures::Repo::new();
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let absent = "0".repeat(head.len());
        crate::reuse_object_reads(|| {
            // A ref or an abbreviation resolves once per read phase. A failure resolves again.
            for (reference, again) in [
                ("HEAD", true),
                (&head[..12], true),
                (&absent, true),
                ("HEAD", false),
                (&head[..12], false),
                (&absent, true),
            ] {
                let started = subcommands(|| {
                    let _ = commit_id(&repo.0, reference);
                });
                let expected: &[&str] = if again { &["rev-parse"] } else { &[] };
                assert_eq!(started, expected, "{reference}");
            }
            assert!(commit_id(&repo.0, &absent).is_err());
            let started = subcommands(|| {
                assert_eq!(commit_id(&repo.0, &head).unwrap(), head);
            });
            assert!(started.is_empty(), "git printed this id for HEAD");
        });
        let started = subcommands(|| {
            assert_eq!(commit_id(&repo.0, &head).unwrap(), head);
        });
        assert_eq!(started, ["rev-parse"], "no reuse outside a scope");
    }

    #[test]
    fn subject_memo_keeps_run_specific_diff_exclusions_separate() {
        let repo = fixtures::Repo::new();
        let base = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        std::fs::create_dir_all(repo.0.join(".adlc/changes/T-first")).unwrap();
        let head = repo.commit(".adlc/changes/T-first/spec.md", "Synthetic run data\n");
        let first = crate::Change {
            base: &base,
            run: "T-first",
        };
        let second = crate::Change {
            base: &base,
            run: "T-second",
        };
        let expected_first = super::subject(&repo.0, &head, Some(first)).unwrap();
        let expected_second = super::subject(&repo.0, &head, Some(second)).unwrap();
        assert_ne!(expected_first, expected_second);
        crate::reuse_object_reads(|| {
            assert_eq!(
                super::subject(&repo.0, &head, Some(first)).unwrap(),
                expected_first
            );
            assert_eq!(
                super::subject(&repo.0, &head, Some(second)).unwrap(),
                expected_second,
                "the run is part of the immutable diff query"
            );
        });
    }

    #[test]
    fn one_local_write_reads_the_write_settings_once() {
        use crate::program::WRITER_READS;
        const TICKET: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
        let repo = fixtures::Repo::new();
        let put = |text: &str| {
            crate::put_evidence(
                &repo.0,
                TICKET,
                crate::EvidenceKind::TestOutput,
                text.as_bytes(),
            )
            .unwrap()
        };
        WRITER_READS.set(0);
        let first = put("first synthetic output\n");
        assert_eq!(WRITER_READS.get(), 1, "one entry shares one settings read");
        put("second synthetic output\n");
        assert_eq!(
            WRITER_READS.get(),
            2,
            "each entry outside a request reads again"
        );
        assert_eq!(
            crate::memo::writer_count(),
            0,
            "no settings outlive the write"
        );
        crate::reuse_object_reads(|| {
            put("third synthetic output\n");
            put("fourth synthetic output\n");
            assert_eq!(
                WRITER_READS.get(),
                3,
                "one request shares one settings read"
            );
            crate::reset_request_reads();
            put("fifth synthetic output\n");
            assert_eq!(
                WRITER_READS.get(),
                4,
                "a check boundary reads the settings again"
            );
            // The signing check shares the write's settings read. A build can write a
            // signing program into the clone's config: only the next read phase sees it.
            crate::program::signing_programs(&repo.0).unwrap();
            assert_eq!(WRITER_READS.get(), 4, "the signing check shares the read");
            fixtures::git(&repo.0, &["config", "gpg.program", "/synthetic/signer"]);
            crate::program::signing_programs(&repo.0).unwrap();
            crate::reset_request_reads();
            assert!(
                crate::program::signing_programs(&repo.0).is_err(),
                "a check boundary reads the signing keys again"
            );
            assert_eq!(WRITER_READS.get(), 5);
            fixtures::git(&repo.0, &["config", "--unset", "gpg.program"]);
            crate::reset_request_reads();
        });
        assert_eq!(
            crate::memo::writer_count(),
            0,
            "no settings outlive the request"
        );
        // Every entry is in the evidence ref.
        let reference = format!("refs/adlc/evidence/{}/{TICKET}", crate::shard(TICKET));
        let listed = fixtures::git(&repo.0, &["ls-tree", "-r", "--name-only", &reference]);
        assert_eq!(listed.lines().count(), 5, "{listed}");
        let hex = first.digest.trim_start_matches("sha256:");
        assert!(listed.contains(hex), "{listed}");
    }

    #[test]
    fn subjects_by_full_ids_compute_once_per_scope() {
        let repo = fixtures::Repo::new();
        let base = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let head = repo.commit("change.txt", "Synthetic change\n");
        SPAWNS.set(0);
        let expected = crate::reuse_object_reads(|| {
            let first = subject(&repo.0, &head, Some(&base)).unwrap();
            let once = SPAWNS.get();
            assert!(once > 0);
            assert_eq!(subject(&repo.0, &head, Some(&base)).unwrap(), first);
            crate::reuse_object_reads(|| {
                assert_eq!(subject(&repo.0, &head, Some(&base)).unwrap(), first);
            });
            assert_eq!(
                SPAWNS.get(),
                once,
                "subject must compute once per full-id pair"
            );
            assert!(
                subject(&repo.0, &head, Some(&head))
                    .unwrap()
                    .patch_id
                    .is_none()
            );
            assert!(subject(&repo.0, &head, None).unwrap().patch_id.is_none());
            assert_eq!(subject(&repo.0, &head, Some(&base)).unwrap(), first);
            first
        });
        for _ in 0..2 {
            let before = SPAWNS.get();
            assert_eq!(subject(&repo.0, &head, Some(&base)).unwrap(), expected);
            assert!(SPAWNS.get() > before, "no subject reuse outside a scope");
        }
        let before = SPAWNS.get();
        crate::reuse_object_reads(|| {
            assert_eq!(subject(&repo.0, &head, Some(&base)).unwrap(), expected);
        });
        assert!(
            SPAWNS.get() > before,
            "a new scope must recompute the subject"
        );
    }

    #[test]
    fn subject_refs_resolve_once_per_read_phase() {
        let repo = fixtures::Repo::new();
        let base = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let head = repo.commit("change.txt", "Synthetic change\n");
        fixtures::git(&repo.0, &["update-ref", "refs/heads/base", &base]);
        crate::reuse_object_reads(|| {
            for (head, base) in [("HEAD", base.as_str()), (head.as_str(), "refs/heads/base")] {
                let first = subject(&repo.0, head, Some(base)).unwrap();
                assert_eq!(subject(&repo.0, head, Some(base)).unwrap(), first);
            }
            for reference in ["HEAD", "refs/heads/base"] {
                let started = subcommands(|| {
                    commit_id(&repo.0, reference).unwrap();
                });
                assert!(started.is_empty(), "{reference} resolves once per phase");
            }
            // Another process moves HEAD. This read phase keeps its answer; the next one
            // reads the ref again.
            let old = subject(&repo.0, "HEAD", Some(&base)).unwrap();
            let new = repo.commit("later.txt", "Later change\n");
            assert_eq!(subject(&repo.0, "HEAD", Some(&base)).unwrap(), old);
            crate::reset_request_reads();
            let current = subject(&repo.0, "HEAD", Some(&base)).unwrap();
            assert_ne!(current.git_commit, old.git_commit);
            assert_eq!(current.git_commit, new);
            // A ref that this process writes is read again after the write.
            assert_eq!(commit_id(&repo.0, "refs/heads/base").unwrap(), base);
            update(&repo.0, "refs/heads/base", &new, Some(&base)).unwrap();
            assert!(
                subject(&repo.0, &new, Some("refs/heads/base"))
                    .unwrap()
                    .patch_id
                    .is_none()
            );
            assert_eq!(resolve(&repo.0, "refs/heads/base").unwrap(), Some(new));
        });
    }

    #[test]
    fn failed_subjects_are_never_memoized() {
        let repo = fixtures::Repo::new();
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let absent = "0".repeat(head.len());
        crate::reuse_object_reads(|| {
            for (head, base) in [(&absent, &head), (&head, &absent)] {
                for _ in 0..2 {
                    let before = SPAWNS.get();
                    assert!(subject(&repo.0, head, Some(base)).is_err());
                    assert!(SPAWNS.get() > before, "failed subjects must retry git");
                }
            }
        });
    }

    #[test]
    fn sha256_subjects_do_not_reuse_forty_character_abbreviations() {
        let owner = fixtures::Repo::empty();
        let path = owner.0.join("sha256");
        fixtures::git(
            &owner.0,
            &[
                "init",
                "--quiet",
                "--initial-branch=main",
                "--object-format=sha256",
                path.to_str().unwrap(),
            ],
        );
        fixtures::git(
            &path,
            &[
                "-c",
                "user.name=Test Author",
                "-c",
                "user.email=author@example.org",
                "commit",
                "--quiet",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Synthetic base",
            ],
        );
        let head = fixtures::git(&path, &["rev-parse", "HEAD"]);
        assert_eq!(head.len(), 64);
        crate::reuse_object_reads(|| {
            let full = subject(&path, &head, Some(&head)).unwrap();
            let before = SPAWNS.get();
            assert_eq!(subject(&path, &head, Some(&head)).unwrap(), full);
            assert_eq!(SPAWNS.get(), before, "full SHA-256 ids should qualify");
            for (commit, base) in [(&head[..40], head.as_str()), (head.as_str(), &head[..40])] {
                for _ in 0..2 {
                    let before = SPAWNS.get();
                    assert_eq!(subject(&path, commit, Some(base)).unwrap(), full);
                    assert!(
                        SPAWNS.get() > before,
                        "abbreviations must not qualify for reuse"
                    );
                }
            }
        });
    }

    #[test]
    fn object_reads_by_full_id_spawn_once_per_scope() {
        let repo = fixtures::Repo::new();
        let oid = repo.commit("statement.json", "{}\n");
        let path = format!("{oid}:statement.json");
        let forms: &[&[&str]] = &[
            &["cat-file", "commit", &oid],
            &["ls-tree", "-z", &oid],
            &["show", "-s", "--format=%B", &oid],
            &["show", &path],
        ];
        SPAWNS.set(0);
        crate::reuse_object_reads(|| {
            for (index, args) in forms.iter().enumerate() {
                let first = run(&repo.0, args, &[]).unwrap();
                assert_eq!(run(&repo.0, args, &[]).unwrap(), first);
                assert_eq!(SPAWNS.get(), index + 1);
                crate::reuse_object_reads(|| {
                    assert_eq!(run(&repo.0, args, &[]).unwrap(), first);
                });
                assert_eq!(SPAWNS.get(), index + 1);
            }
            for round in 0..2 {
                let before = SPAWNS.get();
                run(&repo.0, &["cat-file", "commit", "HEAD"], &[]).unwrap();
                assert!(SPAWNS.get() > before);
                let before = SPAWNS.get();
                assert_eq!(
                    resolve(&repo.0, "refs/heads/main").unwrap(),
                    Some(oid.clone())
                );
                assert_eq!(SPAWNS.get(), before + 1 - round, "a ref resolves once");
            }
        });
        let before = SPAWNS.get();
        for args in forms {
            run(&repo.0, args, &[]).unwrap();
            run(&repo.0, args, &[]).unwrap();
        }
        assert_eq!(SPAWNS.get(), before + 2 * forms.len());
        let before = SPAWNS.get();
        crate::reuse_object_reads(|| {
            for args in forms {
                run(&repo.0, args, &[]).unwrap();
                run(&repo.0, args, &[]).unwrap();
            }
        });
        assert_eq!(SPAWNS.get(), before + forms.len());
    }

    #[test]
    fn failed_object_reads_are_not_reused() {
        let repo = fixtures::Repo::new();
        let absent = "0".repeat(40);
        SPAWNS.set(0);
        crate::reuse_object_reads(|| {
            for expected in 1..=2 {
                assert!(run(&repo.0, &["cat-file", "commit", &absent], &[]).is_err());
                assert_eq!(SPAWNS.get(), expected);
            }
        });
    }

    #[test]
    fn other_threads_do_not_share_a_scope() {
        let repo = fixtures::Repo::new();
        let oid = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        SPAWNS.set(0);
        crate::reuse_object_reads(|| {
            let args = ["cat-file", "commit", oid.as_str()];
            let first = run(&repo.0, &args, &[]).unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    SPAWNS.set(0);
                    for _ in 0..2 {
                        assert_eq!(run(&repo.0, &args, &[]).unwrap(), first);
                    }
                    assert_eq!(SPAWNS.get(), 2);
                    crate::reuse_object_reads(|| {
                        for _ in 0..2 {
                            assert_eq!(run(&repo.0, &args, &[]).unwrap(), first);
                        }
                    });
                    assert_eq!(SPAWNS.get(), 3);
                });
            });
            assert_eq!(run(&repo.0, &args, &[]).unwrap(), first);
            assert_eq!(SPAWNS.get(), 1);
        });
    }

    #[test]
    fn unwinding_clears_object_reads() {
        let repo = fixtures::Repo::new();
        let oid = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let args = ["cat-file", "commit", oid.as_str()];
        SPAWNS.set(0);
        let result = std::panic::catch_unwind(|| {
            crate::reuse_object_reads(|| {
                run(&repo.0, &args, &[]).unwrap();
                crate::reuse_object_reads(|| panic!("synthetic unwind"));
            });
        });
        assert!(result.is_err());
        run(&repo.0, &args, &[]).unwrap();
        crate::reuse_object_reads(|| {
            run(&repo.0, &args, &[]).unwrap();
        });
        assert_eq!(SPAWNS.get(), 3);
    }

    /// Each row writes untracked files and lists them. The listing has each path that the
    /// `.gitignore` rules do not hide, and each ignore file outside a hidden folder, also one
    /// that hides itself. Git does not walk into a hidden folder.
    #[test]
    fn untracked_self_ignores_are_reported_without_walking_ignored_folders() {
        /// A row: its name, the files to write with their text, and the listing.
        type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);
        let rows: &[Row] = &[
            (
                "self-ignoring folders",
                &[
                    (".gitignore", "*\n!sub/\n"),
                    ("sub/.gitignore", "*\n"),
                    ("sub/hidden.rs", "synthetic\n"),
                    ("target/.gitignore", "*\n"),
                    ("target/output", "generated\n"),
                ],
                &[".gitignore", "sub/.gitignore"],
            ),
            (
                "visible and hidden files",
                &[
                    (".gitignore", "*.log\n"),
                    ("a.txt", "a\n"),
                    ("x.log", "x\n"),
                ],
                &[".gitignore", "a.txt"],
            ),
            (
                "an ignore file that names itself",
                &[("sub/.gitignore", ".gitignore\n"), ("sub/kept.txt", "k\n")],
                &["sub/.gitignore", "sub/kept.txt"],
            ),
            (
                "an ignore file in a hidden folder",
                &[(".gitignore", "build/\n"), ("build/.gitignore", "*\n")],
                &[".gitignore"],
            ),
            (
                "a folder whose files are hidden",
                &[
                    (".gitignore", "build/*\n"),
                    ("build/.gitignore", "x\n"),
                    ("build/y", "y\n"),
                ],
                &[".gitignore", "build/.gitignore"],
            ),
            (
                "an ignore file in another case",
                &[
                    (".gitignore", "*\n!s/\n"),
                    ("s/.GitIgnore", "*\n"),
                    ("s/q", "q\n"),
                ],
                &[".gitignore", "s/.GitIgnore"],
            ),
            (
                "a hidden folder named .gitignore",
                &[(".gitignore", ".gitignore/\n"), ("sub/.gitignore/z", "z\n")],
                &[".gitignore"],
            ),
            (
                "a visible folder named .gitignore",
                &[("sub/.gitignore/z", "z\n")],
                &["sub/.gitignore/z"],
            ),
        ];
        for (name, files, expected) in rows {
            let repo = fixtures::Repo::new();
            for (path, text) in *files {
                let path = repo.0.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            assert_eq!(untracked(&repo.0).unwrap(), *expected, "{name}");
        }
    }

    #[test]
    fn update_ref_rejects_stale_old_value() {
        let repo = fixtures::Repo::new();
        let stale = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let current = repo.commit("current.txt", "current\n");
        let new = repo.commit("new.txt", "new\n");
        let reference = "refs/adlc/cert/synthetic";
        update(&repo.0, reference, &current, None).unwrap();
        let result = update(&repo.0, reference, &new, Some(&stale));
        assert!(result.is_err(), "a stale writer must not update the ref");
        assert_eq!(
            resolve(&repo.0, reference).unwrap().as_deref(),
            Some(current.as_str())
        );
    }

    /// The live reads of several full ref names in one `for-each-ref`. Each name gets what
    /// `rev-parse --verify` gives it alone: a missing name does not change the others, a
    /// ref that names a missing object keeps its id, and git's lookup order applies.
    #[test]
    fn live_refs_read_together_match_each_ref_read_alone() {
        let repo = fixtures::Repo::new();
        let top = repo.0.as_path();
        let head = repo.head();
        fixtures::git(top, &["update-ref", "refs/adlc/cert/T-1", &head]);
        fixtures::git(
            top,
            &["update-ref", "refs/heads/refs/adlc/branch/T-1", &head],
        );
        fixtures::git(top, &["update-ref", "refs/adlc/deeper/T-1/x", &head]);
        std::fs::write(
            top.join(".git/refs/adlc/gone"),
            format!("{}\n", "1".repeat(head.len())),
        )
        .unwrap();
        let names: Vec<String> = [
            "refs/adlc/cert/T-1",
            "refs/adlc/reviewed/T-1",
            "refs/adlc/branch/T-1",
            "refs/adlc/deeper/T-1",
            "refs/adlc/gone",
        ]
        .map(String::from)
        .to_vec();
        let alone: Vec<_> = names
            .iter()
            .map(|name| resolve_live(top, name).unwrap())
            .collect();
        assert_eq!(
            alone,
            [
                Some(head.clone()),
                None,
                Some(head.clone()),
                None,
                Some("1".repeat(head.len()))
            ]
        );
        SPAWNS.set(0);
        assert_eq!(resolve_live_refs(top, &names).unwrap(), alone);
        assert_eq!(SPAWNS.get(), 1, "one git start reads every name");
        let mixed = vec!["HEAD".to_string(), names[0].clone()];
        assert_eq!(
            resolve_live_refs(top, &mixed).unwrap(),
            [Some(head.clone()), Some(head.clone())],
            "a name that is not a full ref name is read alone"
        );
        // Inside a request, one listing answers the read phase. Each point where the kept
        // answer must drop reads again and sees the moved ref.
        let other = repo.commit("other.txt", "other\n");
        let first = names[..1].to_vec();
        let moved = |oid: &str| fixtures::git(top, &["update-ref", "refs/adlc/cert/T-1", oid]);
        crate::reuse_object_reads(|| {
            SPAWNS.set(0);
            assert_eq!(
                resolve_live_refs(top, &first).unwrap(),
                [Some(head.clone())]
            );
            moved(&other);
            assert_eq!(
                resolve_live_refs(top, &first).unwrap(),
                [Some(head.clone())],
                "a ref that another process moves is not seen inside the read phase"
            );
            assert_eq!(SPAWNS.get(), 1, "one listing answers the read phase");
            {
                let mut write = std::process::Command::new("synthetic-never-started");
                write.args(["update-ref", "refs/adlc/cert/T-1", &head]);
                let _refs = crate::git_runs(&write);
                moved(&head);
            }
            assert_eq!(
                resolve_live_refs(top, &first).unwrap(),
                [Some(head.clone())],
                "a ref change by this thread reads again"
            );
            assert_eq!(SPAWNS.get(), 2);
            moved(&other);
            crate::check_boundary(|| {
                assert_eq!(
                    resolve_live_refs(top, &first).unwrap(),
                    [Some(other.clone())],
                    "a check boundary reads again"
                );
            });
            assert_eq!(SPAWNS.get(), 3);
        });
        moved(&head);
        crate::reuse_object_reads(|| {
            assert_eq!(
                resolve_live_refs(top, &first).unwrap(),
                [Some(head.clone())],
                "a new request reads again"
            );
        });
        assert_eq!(SPAWNS.get(), 4);
    }
}
