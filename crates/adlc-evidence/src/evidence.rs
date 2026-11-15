use crate::{Error, EvidenceKind, EvidenceRef, Signer, git, sha, sign};
use std::collections::BTreeMap;
use std::path::Path;

/// Stores raw bytes by SHA-256, retaining existing files. Diff copies are refused.
pub fn put_evidence(
    repo: &Path,
    ticket: &str,
    kind: EvidenceKind,
    bytes: &[u8],
) -> Result<EvidenceRef, Error> {
    let known = crate::scrub::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    let scrubbed;
    let bytes = if matches!(kind, EvidenceKind::Screenshot) {
        if known.iter().any(|secret| {
            bytes
                .windows(secret.len())
                .any(|part| part == secret.as_bytes())
        }) {
            return Err(Error::new(
                "The screenshot contains a known secret value.",
                "Remove the secret from the image, then submit the screenshot again.",
            ));
        }
        bytes
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| {
            Error::new(
                "Text evidence must be UTF-8.",
                "Encode the evidence as UTF-8, then submit it again.",
            )
        })?;
        scrubbed = crate::scrub(text, &known);
        scrubbed.as_bytes()
    };
    if bytes
        .split(|b| *b == b'\n')
        .any(|line| line.starts_with(b"diff --git "))
    {
        return Err(Error::new(
            "Raw evidence must not contain a diff copy.",
            "Name the reviewed commits instead of storing their diff, then retry.",
        ));
    }
    let reference = git::reference(&format!("evidence/{}", sha::shard(ticket)), ticket)?;
    let old = git::resolve(repo, &reference)?;
    let hex = sha::hex(bytes);
    let name = match kind {
        EvidenceKind::ReviewPacket => "review-packet",
        EvidenceKind::ReviewerAnswer => "reviewer-answer",
        EvidenceKind::Transcript => "transcript",
        EvidenceKind::Screenshot => "screenshot",
        EvidenceKind::TestOutput => "test-output",
        EvidenceKind::Lesson => "lesson",
    };
    let result = EvidenceRef {
        name: name.into(),
        digest: format!("sha256:{hex}"),
    };
    let mut files = BTreeMap::new();
    if let Some(old) = &old {
        let listing = git::text(repo, &["ls-tree", &format!("{old}:sha256")], &[])?;
        for line in listing.lines() {
            let Some((meta, name)) = line.split_once('\t') else {
                return Err(bad_tree());
            };
            let Some(blob) = meta.strip_prefix("100644 blob ") else {
                return Err(bad_tree());
            };
            if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad_tree());
            }
            files.insert(name.to_string(), blob.to_string());
        }
    }
    if files.contains_key(&hex) {
        return Ok(result);
    }
    files.insert(hex, git::blob(repo, bytes)?);
    let mut listing = String::new();
    for (name, blob) in files {
        listing.push_str(&format!("100644 blob {blob}\t{name}\0"));
    }
    let subtree = git::tree(repo, listing.as_bytes())?;
    let tree = git::tree(repo, format!("040000 tree {subtree}\tsha256\0").as_bytes())?;
    let commit = sign::commit(
        repo,
        &tree,
        old.as_deref(),
        "Store raw evidence",
        &Signer::Unsigned,
        "run",
        None,
    )?;
    git::update(repo, &reference, &commit, old.as_deref())?;
    Ok(result)
}

fn bad_tree() -> Error {
    Error::new(
        "The evidence tree has an unexpected entry.",
        "Restore the original evidence ref, then retry.",
    )
}

/// Pins the reviewed commit without altering the current branch.
pub fn set_reviewed(repo: &Path, ticket: &str, commit: &str) -> Result<(), Error> {
    let reference = git::reference("reviewed", ticket)?;
    let old = git::resolve(repo, &reference)?;
    let commit = git::text(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{commit}}"),
        ],
        &[],
    )?;
    git::update(repo, &reference, &commit, old.as_deref())
}

pub(crate) fn refs(ticket: &str) -> Result<Vec<String>, Error> {
    [
        git::reference("cert", ticket),
        git::reference("reviewed", ticket),
        git::reference(&format!("evidence/{}", sha::shard(ticket)), ticket),
    ]
    .into_iter()
    .collect()
}

/// Reads the run's existing publication refs and their local object ids.
pub fn local_refs(repo: &Path, ticket: &str) -> Result<Vec<(String, String)>, Error> {
    let mut local = Vec::new();
    for reference in refs(ticket)? {
        if let Some(oid) = git::resolve(repo, &reference)? {
            local.push((reference, oid));
        }
    }
    Ok(local)
}

/// Publishes the run's differing refs once. Local-only repositories need no push.
pub fn publish(repo: &Path, ticket: &str) -> Result<(), Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    publish_with(repo, ticket, None, &publisher)
        .map(|_| ())
        .map_err(PublishError::into_error)
}

pub(crate) enum PublishError {
    Preparation(Error),
    Push { error: Error, specs: Vec<String> },
    BranchConflict(Error),
    AncestryCheck(Error),
}

impl PublishError {
    fn into_error(self) -> Error {
        match self {
            Self::Preparation(error)
            | Self::Push { error, .. }
            | Self::BranchConflict(error)
            | Self::AncestryCheck(error) => error,
        }
    }
}

impl From<Error> for PublishError {
    fn from(error: Error) -> Self {
        Self::Preparation(error)
    }
}

/// Returns whether the closing publication includes the run's branch.
pub(crate) fn publish_with(
    repo: &Path,
    ticket: &str,
    branch: Option<(&str, &str)>,
    publisher: &crate::program::Publisher,
) -> Result<bool, PublishError> {
    if !publisher.text(&["remote"])?.lines().any(|r| r == "origin") {
        return Ok(false);
    }
    let local = local_refs(repo, ticket)?;
    if local.is_empty() {
        return Ok(false);
    }
    // ls-remote origin reads the fetch URL, which may not be the push target.
    let (destinations, _) = push_destinations(publisher, "origin")?;
    let branch = match branch {
        Some((name, oid)) if !is_default_branch(repo, name, &destinations, publisher)? => {
            Some((name, oid, format!("refs/heads/{name}")))
        }
        _ => None,
    };
    let mut differing = std::collections::BTreeSet::new();
    let mut branch_differs = false;
    for destination in destinations.lines() {
        let upload_pack = if crate::program::local_url(destination) {
            Some(format!(
                "--upload-pack={}",
                publisher.pack("upload-pack", destination)?
            ))
        } else {
            None
        };
        let mut args = vec!["ls-remote"];
        if let Some(upload_pack) = &upload_pack {
            args.push(upload_pack);
        }
        args.extend(["--refs", "--", destination]);
        args.extend(local.iter().map(|(reference, _)| reference.as_str()));
        if let Some((_, _, reference)) = &branch {
            args.push(reference);
        }
        let remote = publisher.text(&args)?;
        let remote: BTreeMap<_, _> = remote
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(oid, reference)| (reference, oid))
            .collect();
        if let Some((name, certified, reference)) = &branch {
            match remote.get(reference.as_str()).copied() {
                Some(oid) if oid == *certified => {}
                Some(oid) => {
                    let out = git::output(
                        repo,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            "--end-of-options",
                            oid,
                            certified,
                        ],
                        &[],
                    )
                    .map_err(|error| ancestry_error(name, &error.message))?;
                    if !out.status.success() && out.status.code() != Some(1) {
                        return Err(ancestry_error(
                            name,
                            String::from_utf8_lossy(&out.stderr).trim(),
                        ));
                    }
                    if out.status.code() == Some(1) {
                        return Err(PublishError::BranchConflict(Error::new(
                            format!(
                                "origin's `{name}` is at `{oid}`, which the certified commit `{certified}` does not contain."
                            ),
                            format!(
                                "Ask the owner to replace origin's `{name}` by hand if its commits are obsolete, or start a new run on a new branch. Then retry done."
                            ),
                        )));
                    }
                    branch_differs = true;
                }
                _ => branch_differs = true,
            }
        }
        for (reference, oid) in &local {
            if remote.get(reference.as_str()).copied() != Some(oid.as_str()) {
                differing.insert(reference.as_str());
            }
        }
    }
    let mut specs: Vec<_> = local
        .iter()
        .filter(|(reference, _)| differing.contains(reference.as_str()))
        .map(|(reference, _)| format!("{reference}:{reference}"))
        .collect();
    if let Some((_, certified, reference)) = &branch
        && branch_differs
    {
        specs.push(format!("{certified}:{reference}"));
    }
    if !specs.is_empty() {
        push_specs(publisher, "origin", &specs)
            .map_err(|error| PublishError::Push { error, specs })?;
    }
    Ok(branch.is_some())
}

fn ancestry_error(branch: &str, detail: &str) -> PublishError {
    PublishError::AncestryCheck(Error::new(
        format!(
            "Could not check whether the certified commit contains origin's `{branch}`: {detail}."
        ),
        format!("Fetch origin's `{branch}` (unshallow the clone if needed), then retry done."),
    ))
}

fn is_default_branch(
    repo: &Path,
    branch: &str,
    destinations: &str,
    publisher: &crate::program::Publisher,
) -> Result<bool, Error> {
    let mut is_default = false;
    if git::resolve(repo, "refs/remotes/origin/HEAD")?.is_some() {
        is_default = git::text(
            repo,
            &[
                "rev-parse",
                "--symbolic-full-name",
                "refs/remotes/origin/HEAD",
            ],
            &[],
        )? == format!("refs/remotes/origin/{branch}");
    }
    // One atomic push targets every push URL. If any destination calls this its
    // default branch, leave it out of the shared refspecs for all destinations.
    for destination in destinations.lines() {
        let upload_pack = if crate::program::local_url(destination) {
            Some(format!(
                "--upload-pack={}",
                publisher.pack("upload-pack", destination)?
            ))
        } else {
            None
        };
        let mut args = vec!["ls-remote"];
        if let Some(upload_pack) = &upload_pack {
            args.push(upload_pack);
        }
        args.extend(["--symref", "--", destination, "HEAD"]);
        let remote = publisher.text(&args)?;
        is_default |= remote
            .lines()
            .any(|line| line == format!("ref: refs/heads/{branch}\tHEAD"));
    }
    Ok(is_default)
}

/// Pushes only the named run's existing refs, with no force or wildcard.
pub fn push(repo: &Path, remote: &str, ticket: &str) -> Result<(), Error> {
    let mut specs = Vec::new();
    for reference in refs(ticket)? {
        if git::resolve(repo, &reference)?.is_some() {
            specs.push(format!("{reference}:{reference}"));
        }
    }
    if specs.is_empty() {
        return Err(Error::new(
            "There are no evidence refs to push.",
            "Write the certificate first, then push it.",
        ));
    }
    push_specs(
        crate::program::Publisher::new(repo)?.as_ref(),
        remote,
        &specs,
    )
}

fn push_specs(
    publisher: &crate::program::Publisher,
    remote: &str,
    specs: &[String],
) -> Result<(), Error> {
    let (destinations, local) = push_destinations(publisher, remote)?;
    let receive_pack = if local {
        Some(format!(
            "--receive-pack={}",
            publisher.pack("receive-pack", &destinations)?
        ))
    } else {
        None
    };
    let mut args = vec![
        "push",
        "--atomic",
        "--no-follow-tags",
        "--no-verify",
        "--no-recurse-submodules",
    ];
    if let Some(receive_pack) = &receive_pack {
        args.push(receive_pack);
    }
    args.extend(["--", remote]);
    args.extend(specs.iter().map(String::as_str));
    publisher.text(&args)?;
    Ok(())
}

fn push_destinations(
    publisher: &crate::program::Publisher,
    remote: &str,
) -> Result<(String, bool), Error> {
    let destinations = publisher
        .text(&["remote", "get-url", "--push", "--all", remote])
        .unwrap_or_else(|_| remote.to_owned());
    let local = destinations.lines().any(crate::program::local_url);
    if local
        && destinations
            .lines()
            .any(|url| !crate::program::local_url(url))
    {
        return Err(Error::new(
            format!("Cannot publish: {remote} mixes local and network push URLs."),
            format!("Use one kind of push URL for {remote}, then retry."),
        ));
    }
    Ok((destinations, local))
}
