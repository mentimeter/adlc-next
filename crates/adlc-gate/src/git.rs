//! Git object reads run in a disposable bare view, without repository config.
use adlc_evidence::Error;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

pub trait GitRead {
    fn repo(&self) -> &Path;
    fn certificate(&self, view: &Path, id: &str) -> Result<(), Error> {
        copy_local(self.repo(), view, &cert_ref(id), || {
            error(
                "Missing certificate ref; publish refs/adlc/cert for this ticket and check the remote and job token.",
                "Publish the ticket's certificate ref and check the remote and job token, then retry verify.",
            )
        })
    }
    fn evidence(&self, view: &Path, id: &str) -> Result<(), Error> {
        copy_local(self.repo(), view, &evidence_ref(id), || {
            error(
                "Missing base-proof evidence ref; publish the run's evidence and retry.",
                "Publish the run's evidence ref, then retry verify.",
            )
        })
    }
    /// Copies the owner's countersignature of the closing statement `commit` of run `id`
    /// into the view (contract §10, "Owner countersignature"). `Ok(false)` when neither
    /// the ref nor its branch mirror exists.
    fn countersignature(&self, view: &Path, id: &str, commit: &str) -> Result<bool, Error> {
        let reference = adlc_evidence::countersign_ref(id, commit)?;
        copy_local_found(self.repo(), view, &reference)
    }
}
fn cert_ref(id: &str) -> String {
    format!("refs/adlc/cert/{id}")
}
fn evidence_ref(id: &str) -> String {
    format!("refs/adlc/evidence/{}/{id}", adlc_evidence::shard(id))
}

/// The ref that the gate reads a run's chain or evidence from (contract §10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `refs/adlc/<kind>/…`.
    Canonical,
    /// The branch mirror `refs/heads/adlc/<kind>/…`.
    Mirror,
}

/// Why the gate reads no ref.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceRefusal {
    /// Neither ref exists.
    Missing,
    /// Both refs exist and point at different commits.
    Split,
}

impl SourceRefusal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Split => "publication-split",
        }
    }
}

/// Chooses between the canonical ref and its branch mirror, from the object
/// ids that origin reports for them. Both present and different fails closed,
/// so a second chain can never be chosen in place of the first.
pub fn choose_source(
    canonical: Option<&str>,
    mirror: Option<&str>,
) -> Result<Source, SourceRefusal> {
    match (canonical, mirror) {
        (None, None) => Err(SourceRefusal::Missing),
        (Some(_), None) => Ok(Source::Canonical),
        (None, Some(_)) => Ok(Source::Mirror),
        (Some(canonical), Some(mirror)) if canonical == mirror => Ok(Source::Canonical),
        (Some(_), Some(_)) => Err(SourceRefusal::Split),
    }
}

fn split_error(reference: &str, canonical: &str, mirror: &str) -> Error {
    let name = adlc_evidence::mirror_name(reference);
    error(
        format!(
            "publication-split: origin holds {reference} at {canonical} and its branch mirror {name} at {mirror}. The gate reads one chain only, so it reads neither."
        ),
        format!(
            "Find which name the run published: its run state records `publication` (`branches` means the mirror) and `published_refs`. Delete the other name on origin, for example `git push origin :{name}`. Then retry verify."
        ),
    )
}

/// The commit of `reference` in `repo`, or `None` when the ref does not exist.
fn local_tip(repo: &Path, reference: &str) -> Result<Option<String>, Error> {
    let listed = text(
        repo,
        &["for-each-ref", "--format=%(refname)", "--", reference],
    )?;
    if !listed.lines().any(|line| line == reference) {
        return Ok(None);
    }
    resolve(repo, reference).map(Some)
}

/// Copies `reference`, or its branch mirror, from `repo` into the view under
/// the canonical name.
fn copy_local(
    repo: &Path,
    view: &Path,
    reference: &str,
    missing: impl Fn() -> Error,
) -> Result<(), Error> {
    if copy_local_found(repo, view, reference)? {
        Ok(())
    } else {
        Err(missing())
    }
}

/// Like [`copy_local`], with `Ok(false)` when neither name exists.
fn copy_local_found(repo: &Path, view: &Path, reference: &str) -> Result<bool, Error> {
    let mirror = adlc_evidence::mirror_name(reference);
    let canonical_tip = local_tip(repo, reference)?;
    let mirror_tip = local_tip(repo, &mirror)?;
    let sha = match choose_source(canonical_tip.as_deref(), mirror_tip.as_deref()) {
        Ok(Source::Canonical) => canonical_tip,
        Ok(Source::Mirror) => mirror_tip,
        Err(SourceRefusal::Missing) => return Ok(false),
        Err(SourceRefusal::Split) => {
            return Err(split_error(
                reference,
                canonical_tip.as_deref().unwrap_or_default(),
                mirror_tip.as_deref().unwrap_or_default(),
            ));
        }
    };
    let Some(sha) = sha else {
        return Ok(false);
    };
    run(view, &["update-ref", reference, &sha], &[])?;
    Ok(true)
}
pub struct SafeGit(pub PathBuf);
impl GitRead for SafeGit {
    fn repo(&self) -> &Path {
        &self.0
    }
}

pub(crate) const HISTORY_NEXT: &str = "Fetch the base, head and certificate objects, fix the trusted base settings, then retry verify.";

pub(crate) fn error(message: impl Into<String>, next: impl Into<String>) -> Error {
    Error {
        message: message.into(),
        next: next.into(),
    }
}

fn command(top: &Path) -> Result<Command, Error> {
    adlc_evidence::git_read_command(top)
}
pub(crate) fn run(top: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
    let mut command = command(top)?;
    command.args(args);
    // The shared runner drains output while it feeds stdin, so a large diff-tree batch
    // cannot fill both pipes. A write error after git succeeded is an error.
    let out = adlc_evidence::git_output(&mut command, input).map_err(|e| {
        error(
            format!("Cannot run git: {e}."),
            "Fix the cause that the message names on the runner, then retry verify.",
        )
    })?;
    if !out.status.success() {
        let operation = args.first().copied().unwrap_or("git");
        let next = match operation {
            "patch-id" if args.get(1) == Some(&"--verbatim") && out.status.code() == Some(129) => {
                "Upgrade git to 2.39 or later, then retry verify."
            }
            "rev-parse" => {
                "Fetch the requested ref and its full commit history, then retry verify."
            }
            "cat-file" | "ls-tree" => {
                "Fetch the missing commit, tree and blob objects, then retry verify."
            }
            "merge-base" | "rev-list" => {
                "Fetch the base and head history without a shallow boundary, then retry verify."
            }
            "init" => "Check temporary-directory permissions and free space, then retry verify.",
            "update-ref" => {
                "Check temporary-directory permissions and fetch the certificate objects, then retry verify."
            }
            _ => "Check the clone and fetch the required objects, then retry verify.",
        };
        return Err(Error {
            message: format!("Cannot read git objects ({operation})."),
            next: next.into(),
        });
    }
    Ok(out.stdout)
}
pub(crate) fn text(top: &Path, args: &[&str]) -> Result<String, Error> {
    String::from_utf8(run(top, args, &[])?)
        .map(|s| s.trim().into())
        .map_err(|_| {
            error(
                "Git returned non-UTF-8 data.",
                "Check the clone's git configuration and git version, then retry verify.",
            )
        })
}
/// The commit id of `reference`. Inside one verify, a full id that git already printed
/// for this repository is not resolved again.
pub(crate) fn resolve(top: &Path, reference: &str) -> Result<String, Error> {
    adlc_evidence::reuse_commit(top, reference, || {
        text(
            top,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
        )
    })
}

/// Whether `ancestor` is an ancestor of `descendant`. Inside one verify, the answer for
/// two commit ids that [`resolve`] printed is kept.
pub(crate) fn is_ancestor(top: &Path, ancestor: &str, descendant: &str) -> Result<bool, Error> {
    adlc_evidence::reuse_ancestry(top, ancestor, descendant, || {
        ancestry(top, ancestor, descendant)
    })
}

/// The merge base of `base` and `head`. Inside one verify, the answer for two full ids is
/// kept until the next check boundary.
pub(crate) fn merge_base(top: &Path, base: &str, head: &str) -> Result<String, Error> {
    adlc_evidence::reuse_merge_base(top, base, head, || text(top, &["merge-base", base, head]))
}

fn ancestry(top: &Path, ancestor: &str, descendant: &str) -> Result<bool, Error> {
    let status = command(top)?
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| {
            error(
                format!("Cannot compare statement ancestry: cannot run git: {e}."),
                "Fix the cause that the message names on the runner, then retry verify.",
            )
        })?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(error(
            "Cannot compare statement ancestry; fetch the base, head and subject history, then retry.",
            HISTORY_NEXT,
        )),
    }
}

pub(crate) fn verbatim_patch_id(
    top: &Path,
    commit: &str,
    change: adlc_evidence::Change<'_>,
) -> Result<String, Error> {
    let diff = adlc_evidence::run_data::change_diff(top, commit, change)?;
    let id = run(top, &["patch-id", "--verbatim"], &diff)?;
    let id = std::str::from_utf8(&id).map_err(|_| {
        error(
            "Git returned non-UTF-8 data.",
            "Check the clone's git configuration and git version, then retry verify.",
        )
    })?;
    // An empty diff has no patch id and cannot equal a non-empty candidate diff.
    Ok(id.split_whitespace().next().unwrap_or_default().into())
}

/// Frozen paths that any commit after `first` changed. `base` is the pull
/// request's base: its own commits are not the change's edits.
pub(crate) fn changed_frozen_paths(
    top: &Path,
    base: &str,
    first: &str,
    head: &str,
    paths: &[String],
) -> Result<BTreeSet<String>, Error> {
    // Filter raw paths here so the frozen set cannot exceed the OS argv limit.
    let frozen: BTreeMap<_, _> = paths.iter().map(|p| (p.as_bytes(), p)).collect();
    let mut changed = BTreeSet::new();
    let history = text(
        top,
        &["rev-list", "--ancestry-path", &format!("{first}..{head}")],
    )?;
    // Compare each snapshot to test-first, not just head. This also catches a
    // transient edit or mode change that a later commit restores, across merges.
    let input: String = history
        .lines()
        .map(|commit| format!("{first} {commit}\n"))
        .collect();
    for paths in raw_paths(top, &[], &input)?.values() {
        for path in paths {
            mark_frozen(&frozen, path, &mut changed);
        }
    }
    // A side branch can fork before test-first, edit a frozen file, restore it
    // and merge. Its commits are not on the ancestry path. A commit counts only
    // where it differs from all of its parents and from test-first. So a commit
    // that never touched a frozen file, or that wrote the frozen content, passes.
    // Ancestry-path commits were compared above.
    let ancestry: BTreeSet<_> = history.lines().collect();
    let all = text(
        top,
        &["rev-list", head, &format!("^{first}"), &format!("^{base}")],
    )?;
    let side: Vec<_> = all.lines().filter(|c| !ancestry.contains(c)).collect();
    if side.is_empty() {
        return Ok(changed);
    }
    let input: String = side.iter().map(|c| format!("{c} {first}\n")).collect();
    let from_first = raw_paths(top, &[], &input)?;
    let input: String = side.iter().map(|c| format!("{c}\n")).collect();
    for (commit, own) in raw_paths(top, &["-c", "--root"], &input)? {
        let Some(differs) = from_first.get(&commit) else {
            continue;
        };
        for path in own.intersection(differs) {
            mark_frozen(&frozen, path, &mut changed);
        }
    }
    Ok(changed)
}

/// Runs one batched `diff-tree --stdin` and groups the raw paths by the
/// commit id that git prints before each non-empty diff.
fn raw_paths(
    top: &Path,
    extra: &[&str],
    input: &str,
) -> Result<BTreeMap<Vec<u8>, BTreeSet<Vec<u8>>>, Error> {
    let mut args = vec!["diff-tree", "--stdin", "-z", "-r", "--raw", "--no-renames"];
    args.extend_from_slice(extra);
    args.push("--");
    let invalid = || {
        error(
            "Invalid test-file diff; check git and fetch the full head history, then retry.",
            HISTORY_NEXT,
        )
    };
    let raw = run(top, &args, input.as_bytes())?;
    let mut fields = raw.split(|b| *b == 0);
    let mut groups = BTreeMap::<_, BTreeSet<_>>::new();
    let mut commit = None;
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        if !field.starts_with(b":") {
            commit = Some(field.to_vec());
            continue;
        }
        let path = fields.next().ok_or_else(invalid)?;
        let commit = commit.clone().ok_or_else(invalid)?;
        groups.entry(commit).or_default().insert(path.to_vec());
    }
    Ok(groups)
}

fn mark_frozen(frozen: &BTreeMap<&[u8], &String>, path: &[u8], changed: &mut BTreeSet<String>) {
    let mut ancestor = path;
    loop {
        if let Some(path) = frozen.get(ancestor) {
            changed.insert((*path).clone());
            return;
        }
        // A frozen file replaced by a directory is still that frozen path's
        // change. Compare whole components, never a textual prefix or glob.
        let Some(slash) = ancestor.iter().rposition(|b| *b == b'/') else {
            return;
        };
        ancestor = &ancestor[..slash];
    }
}

fn create_view_directory(path: &Path) -> Result<(), Error> {
    std::fs::create_dir(path).map_err(|_| {
        error(
            "Cannot create the isolated git view; check temporary-directory permissions.",
            "Check temporary-directory permissions and free space, then retry verify.",
        )
    })
}

pub(crate) struct View {
    pub path: PathBuf,
    pub base: String,
    pub head: String,
}
impl View {
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    pub fn new(top: &Path, base: &str, head: &str) -> Result<Self, Error> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let base = resolve(top, base)?;
        let head = resolve(top, head)?;
        let common = text(
            top,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        // scratch: allow: production code; View removes this folder in Drop.
        let path = std::env::temp_dir().join(format!(
            "adlc-gate-{}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        create_view_directory(&path)?;
        let mut view = Self { path, base, head };
        let target = view.path.to_str().ok_or_else(|| {
            error("Unsupported temporary-directory path; set TMPDIR to a UTF-8 path, then retry verify.", "Set TMPDIR to a UTF-8 path, then retry verify.")
        })?;
        run(top, &["init", "--bare", "--quiet", target], &[])?;
        // Every reader names the view by one path, so the request opens one object batch
        // for it. Other readers resolve links in the temporary folder, such as /var on macOS.
        view.path = view.path.canonicalize().map_err(|_| {
            error(
                "Cannot locate the isolated git view.",
                "Check temporary-directory permissions, then retry verify.",
            )
        })?;
        // Only the object database is shared. No config, attributes, hooks,
        // index, grafts, replace refs or files from the change are shared.
        let objects = PathBuf::from(common).join("objects");
        if objects.to_string_lossy().contains(['\n', '\r']) {
            return Err(error(
                "Unsupported object-directory path; move the clone and retry.",
                "Move the clone to a path without line breaks, then retry verify.",
            ));
        }
        std::fs::write(
            view.path.join("objects/info/alternates"),
            format!("{}\n", objects.display()),
        )
        .map_err(|_| {
            error(
                "Cannot connect the isolated object database.",
                "Check temporary-directory permissions and free space, then retry verify.",
            )
        })?;
        // The view reads the repository's object store, so the base and head that git
        // resolved there are commits in the view too. Later reads of the view, such as
        // merge bases, are then kept for the request instead of starting git each time.
        for commit in [&view.base, &view.head] {
            adlc_evidence::reuse_commit(&view.path, commit, || Ok::<_, Error>(commit.clone()))?;
        }
        Ok(view)
    }
}
impl Drop for View {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn file(top: &Path, commit: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    // ls-tree distinguishes absent files from missing/corrupt objects. A request reads
    // each entry and blob of a full commit id once.
    let read =
        |args: &[&str]| adlc_evidence::reuse_object_output(top, args, || run(top, args, &[]));
    let entry = read(&["ls-tree", "-z", commit, "--", path])?;
    if entry.is_empty() {
        return Ok(None);
    }
    if !entry.starts_with(b"100644 blob ") && !entry.starts_with(b"100755 blob ") {
        return Err(error(
            "Expected a regular data file; remove the symlink or submodule.",
            "Replace the symlink or submodule with a regular data file, commit it, then retry verify.",
        ));
    }
    Ok(Some(read(&[
        "cat-file",
        "blob",
        &format!("{commit}:{path}"),
    ])?))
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
        self.fetch_reference(view, id, Kind::Certificate).map(drop)
    }
    fn evidence(&self, view: &Path, id: &str) -> Result<(), Error> {
        self.fetch_reference(view, id, Kind::Evidence).map(drop)
    }
    fn countersignature(&self, view: &Path, id: &str, commit: &str) -> Result<bool, Error> {
        self.fetch_reference(view, id, Kind::Countersignature(commit))
    }
}
/// The ref that [`FetchingGit`] fetches for a run.
#[derive(Clone, Copy)]
enum Kind<'a> {
    Certificate,
    Evidence,
    /// The owner's countersignature of this closing statement commit. It may be missing.
    Countersignature(&'a str),
}
impl FetchingGit {
    /// Fetches the ref of `kind`, or its branch mirror, into the view. `Ok(false)` only
    /// for a countersignature that origin does not hold.
    fn fetch_reference(&self, view: &Path, id: &str, kind: Kind<'_>) -> Result<bool, Error> {
        if !self
            .remote
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || self.remote.is_empty()
        {
            return Err(error(
                "Use a remote name such as origin, then retry.",
                "Set the certificate remote to a valid remote name, then retry verify.",
            ));
        }
        let key = format!("remote.{}.url", self.remote);
        let configured = text(&self.top, &["config", "--local", "--get", &key]);
        // Offline/local repositories can already hold the required cert ref.
        let url = match configured {
            Ok(url) => url,
            Err(_) => {
                let local = SafeGit(self.top.clone());
                return match kind {
                    Kind::Certificate => local.certificate(view, id).map(|()| true),
                    Kind::Evidence => local.evidence(view, id).map(|()| true),
                    Kind::Countersignature(commit) => local.countersignature(view, id, commit),
                };
            }
        };
        let url = url
            .strip_prefix("git@github.com:")
            .map(|p| format!("https://github.com/{p}"))
            .unwrap_or(url);
        let rest = url.strip_prefix("https://").ok_or_else(|| {
            error("Set the certificate remote to a GitHub HTTPS URL; remote helpers and local transports are refused.", "Set the certificate remote to an https://github.com/ URL, then retry verify.")
        })?;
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
                "Set the certificate remote to an https://github.com/ URL, then retry verify.",
            ));
        }
        let reference = match kind {
            Kind::Certificate => cert_ref(id),
            Kind::Evidence => evidence_ref(id),
            Kind::Countersignature(commit) => adlc_evidence::countersign_ref(id, commit)?,
        };
        let fetch_failed = || {
            if self.token.is_some() {
                Error {
                    message: format!("Cannot fetch {reference} with GITHUB_TOKEN."),
                    next: format!(
                        "Check that {reference} is on the remote, that GITHUB_TOKEN has contents: read on this repository, and that the runner can reach github.com over HTTPS without a proxy or custom CA, then retry verify."
                    ),
                }
            } else {
                Error {
                    message: format!("Cannot fetch {reference}, and GITHUB_TOKEN is not set."),
                    next: format!(
                        "Set GITHUB_TOKEN with contents: read and check that {reference} is on the remote, then retry verify."
                    ),
                }
            }
        };
        // Read both names in one listing, so a missing ref is not a fetch error.
        let mirror = adlc_evidence::mirror_name(&reference);
        let listing = remote_command(
            view,
            self.token.as_deref(),
            &["ls-remote", "--refs", "--", &url, &reference, &mirror],
        )?
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| Error {
            message: "Cannot run git for the certificate fetch.".into(),
            next: "Check that git is on PATH and runnable, then retry verify.".into(),
        })?;
        if !listing.status.success() {
            return Err(fetch_failed());
        }
        let listing = String::from_utf8_lossy(&listing.stdout);
        let tip = |name: &str| {
            listing.lines().find_map(|line| {
                let (oid, found) = line.split_once('\t')?;
                (found == name).then(|| oid.to_owned())
            })
        };
        let (canonical_tip, mirror_tip) = (tip(&reference), tip(&mirror));
        let (source, expected) =
            match choose_source(canonical_tip.as_deref(), mirror_tip.as_deref()) {
                Ok(Source::Canonical) => (reference.clone(), canonical_tip),
                Ok(Source::Mirror) => (mirror.clone(), mirror_tip),
                // A missing countersignature is the gate's finding, not a fetch error.
                Err(SourceRefusal::Missing) if matches!(kind, Kind::Countersignature(_)) => {
                    return Ok(false);
                }
                Err(SourceRefusal::Missing) => return Err(fetch_failed()),
                Err(SourceRefusal::Split) => {
                    return Err(split_error(
                        &reference,
                        canonical_tip.as_deref().unwrap_or_default(),
                        mirror_tip.as_deref().unwrap_or_default(),
                    ));
                }
            };
        let mut cmd = fetch_from(view, &url, &source, &reference, self.token.as_deref())?;
        let _refs = adlc_evidence::git_runs(&cmd);
        let out = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Drop git's stderr on purpose so remote text stays out of the report.
            .stderr(Stdio::null())
            .status()
            .map_err(|_| Error {
                message: "Cannot run git for the certificate fetch.".into(),
                next: "Check that git is on PATH and runnable, then retry verify.".into(),
            })?;
        if !out.success() {
            return Err(fetch_failed());
        }
        // The ref moved between the listing and the fetch: read nothing. The
        // listing names the unpeeled object, so compare that.
        let fetched = text(
            view,
            &["rev-parse", "--verify", "--end-of-options", &reference],
        )?;
        if expected.as_deref() != Some(fetched.as_str()) {
            return Err(error(
                format!("{source} moved on origin while verify read it."),
                "Retry verify after the run's publication finishes.",
            ));
        }
        Ok(true)
    }
}
/// Fetches `reference` on origin into the same name in the view.
#[cfg(test)]
fn fetch_command(
    view: &Path,
    url: &str,
    reference: &str,
    token: Option<&str>,
) -> Result<Command, Error> {
    fetch_from(view, url, reference, reference, token)
}
/// Fetches `source` on origin into `reference` in the view.
fn fetch_from(
    view: &Path,
    url: &str,
    source: &str,
    reference: &str,
    token: Option<&str>,
) -> Result<Command, Error> {
    remote_command(
        view,
        token,
        &[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            url,
            &format!("+{source}:{reference}"),
        ],
    )
}
/// A git command for origin over HTTPS only, with no credential helper.
fn remote_command(view: &Path, token: Option<&str>, tail: &[&str]) -> Result<Command, Error> {
    let mut cmd = command(view)?;
    cmd.env("GIT_ALLOW_PROTOCOL", "https");
    cmd.args([
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.https.allow=always",
        "-c",
        "credential.helper=",
        "-c",
        "http.followRedirects=false",
    ]);
    cmd.args(tail);
    if let Some(token) = token {
        if token.bytes().any(|b| b.is_ascii_control()) {
            return Err(error(
                "Set GITHUB_TOKEN without control characters and retry.",
                "Set GITHUB_TOKEN without control characters, then retry verify.",
            ));
        }
        let auth = basic(&format!("x-access-token:{token}"));
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {auth}"));
    }
    Ok(cmd)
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

#[cfg(test)]
pub(crate) use adlc_conformance::repo as test_repo;

#[cfg(test)]
mod tests {
    use super::test_repo as repo;
    use super::*;

    #[test]
    fn next_action_remote_and_token() {
        let repo = repo::Repo::new();
        let invalid = FetchingGit {
            top: repo.0.clone(),
            remote: "invalid/name".into(),
            token: None,
        };
        let e = invalid.certificate(&repo.0, "synthetic").unwrap_err();
        assert_eq!(e.message, "Use a remote name such as origin, then retry.");
        assert_eq!(
            e.next,
            "Set the certificate remote to a valid remote name, then retry verify."
        );
        let e = fetch_command(
            &repo.0,
            "https://github.com/example/synthetic",
            "refs/adlc/cert/synthetic",
            Some("bad\nvalue"),
        )
        .unwrap_err();
        assert_eq!(
            e.message,
            "Set GITHUB_TOKEN without control characters and retry."
        );
        assert_eq!(
            e.next,
            "Set GITHUB_TOKEN without control characters, then retry verify."
        );
    }

    #[test]
    fn next_action_remote_url() {
        let repo = repo::Repo::new();
        repo::git(&repo.0, &["remote", "add", "origin", "file:///synthetic"]);
        let git = FetchingGit {
            top: repo.0.clone(),
            remote: "origin".into(),
            token: None,
        };
        let e = git.certificate(&repo.0, "synthetic").unwrap_err();
        assert_eq!(
            e.message,
            "Set the certificate remote to a GitHub HTTPS URL; remote helpers and local transports are refused."
        );
        assert_eq!(
            e.next,
            "Set the certificate remote to an https://github.com/ URL, then retry verify."
        );
        repo::git(
            &repo.0,
            &[
                "remote",
                "set-url",
                "origin",
                "https://example.org/synthetic",
            ],
        );
        let e = git.certificate(&repo.0, "synthetic").unwrap_err();
        assert_eq!(
            e.message,
            "Use a github.com HTTPS remote for certificate fetches."
        );
        assert_eq!(
            e.next,
            "Set the certificate remote to an https://github.com/ URL, then retry verify."
        );
    }

    #[test]
    fn next_action_temporary_directory() {
        let repo = repo::Repo::new();
        let invalid = repo.0.join("temporary-file");
        std::fs::write(&invalid, "synthetic").unwrap();
        let e = create_view_directory(&invalid.join("view")).unwrap_err();
        assert_eq!(
            e.message,
            "Cannot create the isolated git view; check temporary-directory permissions."
        );
        assert_eq!(
            e.next,
            "Check temporary-directory permissions and free space, then retry verify."
        );
    }

    #[test]
    fn next_action_history_read_unchanged() {
        let repo = repo::Repo::new();
        let e = is_ancestor(&repo.0, "missing-ancestor", "missing-descendant").unwrap_err();
        assert_eq!(
            e.message,
            "Cannot compare statement ancestry; fetch the base, head and subject history, then retry."
        );
        assert_eq!(
            e.next,
            "Fetch the base, head and certificate objects, fix the trusted base settings, then retry verify."
        );
    }

    #[test]
    fn evidence_fetch_uses_the_run_evidence_ref() {
        let repo = repo::Repo::new();
        let run = "T-00000000000000000000000000";
        let reference = evidence_ref(run);
        let cmd = fetch_command(
            &repo.0,
            "https://github.com/example/synthetic.git",
            &reference,
            None,
        )
        .unwrap();
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert!(args.ends_with(&[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            "https://github.com/example/synthetic.git",
            &format!("+{reference}:{reference}"),
        ]));
    }

    #[test]
    fn certificate_fetch_allows_https_only() {
        let repo = repo::Repo::new();
        let token = ["gh", "p_", &"x".repeat(36)].concat();
        let cmd = fetch_command(
            &repo.0,
            "https://github.com/example/synthetic.git",
            "refs/adlc/cert/synthetic",
            Some(&token),
        )
        .unwrap();
        let env: BTreeMap<_, _> = cmd.get_envs().collect();
        for (key, value) in [
            ("GIT_ALLOW_PROTOCOL", "https"),
            ("GIT_NO_LAZY_FETCH", "1"),
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "http.extraHeader"),
        ] {
            assert_eq!(
                env[std::ffi::OsStr::new(key)],
                Some(value.as_ref()),
                "{key}"
            );
        }
        assert_eq!(
            env[std::ffi::OsStr::new("GIT_CONFIG_VALUE_0")],
            Some(std::ffi::OsStr::new(&format!(
                "Authorization: Basic {}",
                basic(&format!("x-access-token:{token}"))
            )))
        );
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        for setting in [
            "protocol.allow=never",
            "protocol.https.allow=always",
            "credential.helper=",
            "http.followRedirects=false",
        ] {
            assert!(args.windows(2).any(|pair| pair == ["-c", setting]));
        }
        assert!(args.ends_with(&[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            "https://github.com/example/synthetic.git",
            "+refs/adlc/cert/synthetic:refs/adlc/cert/synthetic",
        ]));
        assert!(args.iter().all(|arg| !arg.contains(&token)));
        let read = command(&repo.0).unwrap();
        assert!(read.get_envs().any(|(key, value)| {
            key == "GIT_ALLOW_PROTOCOL" && value == Some(std::ffi::OsStr::new(""))
        }));
    }

    #[test]
    fn certificate_fetch_reaches_https_without_network() {
        let repo = repo::Repo::new();
        let mut cmd = fetch_command(
            &repo.0,
            "https://127.0.0.1:1/x",
            "refs/adlc/cert/synthetic",
            None,
        )
        .unwrap();
        let out = repo::run_command(&mut cmd, &[], repo::COMMAND_TIMEOUT).unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            !stderr.contains("transport 'https' not allowed"),
            "{stderr}"
        );
        assert!(stderr.contains("Failed to connect"), "{stderr}");
    }

    #[test]
    fn local_read_takes_the_branch_mirror_and_refuses_a_split() {
        let repo = repo::Repo::new();
        let first = repo.commit("a.txt", "a\n");
        let second = repo.commit("b.txt", "b\n");
        let canonical = "refs/adlc/cert/synthetic";
        let mirror = "refs/heads/adlc/cert/synthetic";
        let local = SafeGit(repo.0.clone());

        let view = View::new(&repo.0, "HEAD", "HEAD").unwrap();
        let missing = local.certificate(&view.path, "synthetic").unwrap_err();
        assert!(
            missing.message.starts_with("Missing certificate ref"),
            "{}",
            missing.message
        );

        repo::git(&repo.0, &["update-ref", mirror, &first]);
        local.certificate(&view.path, "synthetic").unwrap();
        assert_eq!(resolve(&view.path, canonical).unwrap(), first);

        repo::git(&repo.0, &["update-ref", canonical, &first]);
        let view = View::new(&repo.0, "HEAD", "HEAD").unwrap();
        local.certificate(&view.path, "synthetic").unwrap();
        assert_eq!(resolve(&view.path, canonical).unwrap(), first);

        repo::git(&repo.0, &["update-ref", mirror, &second]);
        let view = View::new(&repo.0, "HEAD", "HEAD").unwrap();
        let split = local.certificate(&view.path, "synthetic").unwrap_err();
        assert!(
            split.message.starts_with(&format!(
                "publication-split: origin holds {canonical} at {first} and its branch mirror {mirror} at {second}."
            )),
            "{}",
            split.message
        );
        assert!(
            split.next.contains(&format!("git push origin :{mirror}")),
            "{}",
            split.next
        );
        assert!(
            text(&view.path, &["for-each-ref", "refs/adlc/"])
                .unwrap()
                .is_empty(),
            "a split copies nothing into the view"
        );
    }

    #[test]
    fn certificate_fetch_refuses_file_transport() {
        let repo = repo::Repo::new();
        let remote = repo.bare();
        let reference = "refs/adlc/cert/synthetic";
        repo::git(&repo.0, &["push", "origin", &format!("HEAD:{reference}")]);
        let view = View::new(&repo.0, "HEAD", "HEAD").unwrap();
        let mut cmd = fetch_command(
            &view.path,
            &format!("file://{}", remote.display()),
            reference,
            None,
        )
        .unwrap();
        let out = repo::run_command(&mut cmd, &[], repo::COMMAND_TIMEOUT).unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(stderr.contains("transport 'file' not allowed"), "{stderr}");
        assert!(resolve(&view.path, reference).is_err());
    }

    #[test]
    fn base_commits_are_not_frozen_edits() {
        let repo = repo::Repo::new();
        let root = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        std::fs::create_dir(repo.0.join("tests")).unwrap();
        let first = repo.commit("tests/frozen.rs", "// Synthetic frozen test\n");
        // A branch forks before test-first, edits the frozen path and restores it.
        repo::git(&repo.0, &["checkout", "--quiet", "--detach", &root]);
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        repo.commit("tests/frozen.rs", "// Synthetic branch edit\n");
        repo::git(&repo.0, &["rm", "--quiet", "--", "tests/frozen.rs"]);
        repo::git(
            &repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic restore",
            ],
        );
        let branch = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        repo::git(&repo.0, &["checkout", "--quiet", "--detach", &first]);
        repo::git(
            &repo.0,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "--no-gpg-sign",
                "-m",
                "Synthetic merge",
                &branch,
            ],
        );
        let head = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        let paths = ["tests/frozen.rs".to_string()];
        // As the pull request's own side branch, the edit counts.
        assert_eq!(
            changed_frozen_paths(&repo.0, &root, &first, &head, &paths).unwrap(),
            BTreeSet::from([paths[0].clone()])
        );
        // As base history merged into the pull request, it does not.
        assert!(
            changed_frozen_paths(&repo.0, &branch, &first, &head, &paths)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn many_frozen_paths_pass_without_argv_limit() {
        let repo = repo::Repo::new();
        std::fs::create_dir(repo.0.join("tests")).unwrap();
        let paths: Vec<_> = (0..2000)
            .map(|index| format!("tests/{index:04}_synthetic_frozen_file_name.rs"))
            .collect();
        for path in &paths {
            std::fs::write(repo.0.join(path), "// Synthetic frozen file\n").unwrap();
        }
        repo::git(&repo.0, &["add", "--", "tests"]);
        repo::git(
            &repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic frozen files",
            ],
        );
        let first = repo::git(&repo.0, &["rev-parse", "HEAD"]);
        let head = repo.commit("source.rs", "// Unrelated change\n");
        assert!(
            changed_frozen_paths(&repo.0, &first, &first, &head, &paths)
                .unwrap()
                .is_empty()
        );
        let head = repo.commit(&paths[1999], "// Changed frozen file\n");
        assert_eq!(
            changed_frozen_paths(&repo.0, &first, &first, &head, &paths).unwrap(),
            BTreeSet::from([paths[1999].clone()])
        );
    }
}
