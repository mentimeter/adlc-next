use crate::{
    ChainReport, Error, PREDICATE_TYPE, STATEMENT_TYPE, Signer, Statement, Verify, git, sha, sign,
    statement,
};
use std::path::Path;

fn invalid(commit: &str, reason: &str) -> Error {
    Error::new(
        format!("Certificate commit {commit}: {reason}."),
        "Restore the original certificate ref, then check the chain again.",
    )
}

pub(crate) fn closing(step: &str) -> bool {
    matches!(step, "minimal" | "certificate")
}

/// Reads root first. Each commit must have one file and at most one parent.
pub fn read_chain(repo: &Path, ticket: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let reference = git::reference("cert", ticket)?;
    let mut tip = git::resolve(repo, &reference)?;
    let mut entries = Vec::new();
    while let Some(commit) = tip {
        let raw = git::run(repo, &["cat-file", "commit", &commit], &[])
            .map_err(|e| invalid(&commit, &e.message))?;
        let header = raw.split(|b| *b == b'\n').take_while(|s| !s.is_empty());
        let parents: Vec<_> = header
            .filter_map(|line| line.strip_prefix(b"parent "))
            .collect();
        if parents.len() > 1 {
            return Err(invalid(&commit, "a statement cannot have multiple parents"));
        }
        tip = parents
            .first()
            .map(|p| String::from_utf8_lossy(p).into_owned());
        let tree = git::run(repo, &["ls-tree", "-z", &commit], &[])?;
        let files: Vec<_> = tree.split(|b| *b == 0).filter(|s| !s.is_empty()).collect();
        if files.len() != 1
            || !files[0].starts_with(b"100644 blob ")
            || !files[0].ends_with(b"\tstatement.json")
        {
            return Err(invalid(
                &commit,
                "the tree must contain only statement.json as a regular file",
            ));
        }
        let bytes = git::run(repo, &["show", &format!("{commit}:statement.json")], &[])?;
        entries.push((commit, bytes));
    }
    entries.reverse();
    Ok(entries)
}

/// Checks exact stored bytes and every link. Unsigned mode is not authentication.
pub fn check_chain(repo: &Path, ticket: &str, verify: &Verify) -> Result<ChainReport, Error> {
    let entries = read_chain(repo, ticket)?;
    check_entries(repo, ticket, verify, &entries)?;
    let mut signatures = Vec::new();
    for (commit, bytes) in &entries {
        let st = statement::decode(commit, bytes)?;
        let actor = sign::actor(repo, commit)?;
        let outcome = if st.predicate.step == "plan-approval" && actor != "person" {
            crate::Outcome::EvidenceOnly {
                reason: "approval-by-run".into(),
            }
        } else if !sign::has_signature(repo, commit)? {
            crate::Outcome::Unsigned
        } else if let Verify::Host(host, domain) = verify {
            let answer = host.verify(commit)?;
            if answer.sha != *commit {
                return Err(invalid(commit, "host verification SHA does not match"));
            }
            crate::judge(&answer, domain, &st.predicate.step, &actor)
        } else {
            crate::Outcome::EvidenceOnly {
                reason: "identity-not-checked".into(),
            }
        };
        signatures.push(crate::SignatureEntry {
            sha: commit.clone(),
            outcome,
        });
    }
    Ok(ChainReport {
        signed: !entries.is_empty() && matches!(verify, Verify::AllowedSigners(_)),
        commits: entries.into_iter().map(|e| e.0).collect(),
        signatures: crate::SignatureReport::new(signatures),
    })
}

fn check_entries(
    repo: &Path,
    ticket: &str,
    verify: &Verify,
    entries: &[(String, Vec<u8>)],
) -> Result<(), Error> {
    let mut previous = None;
    for (i, (commit, bytes)) in entries.iter().enumerate() {
        let st = statement::decode(commit, bytes)?;
        if statement::encode(&st)? != *bytes {
            return Err(invalid(
                commit,
                "statement bytes are not canonical JSON followed by one newline",
            ));
        }
        if st._type != STATEMENT_TYPE
            || st.predicate_type != PREDICATE_TYPE
            || st.predicate.ticket != ticket
        {
            return Err(invalid(commit, "statement type or ticket does not match"));
        }
        if st.predicate.previous != previous {
            return Err(invalid(
                commit,
                "previous does not match the preceding statement's SHA-256",
            ));
        }
        if closing(&st.predicate.step) && i + 1 != entries.len() {
            return Err(invalid(commit, "a closing statement must be last"));
        }
        sign::verify(repo, commit, verify)?;
        previous = Some(sha::digest(bytes));
    }
    Ok(())
}

/// Appends with compare-and-swap; it never changes HEAD, the index or files.
pub fn append(repo: &Path, ticket: &str, st: Statement, signer: &Signer) -> Result<String, Error> {
    append_actor(repo, ticket, st, signer, "run", true)
}

/// Closing publishes all refs together after the reviewed ref is pinned.
pub(crate) fn append_local(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    append_actor(repo, ticket, st, signer, "run", false)
}

/// The terminal approval boundary uses `person`; the engine always uses `append`.
pub fn append_person(
    repo: &Path,
    ticket: &str,
    st: Statement,
    signer: &Signer,
) -> Result<String, Error> {
    if st.predicate.step != "plan-approval" {
        return Err(Error::new(
            "Person statements are only plan approvals.",
            "Use append for engine statements.",
        ));
    }
    append_actor(repo, ticket, st, signer, "person", true)
}

fn append_actor(
    repo: &Path,
    ticket: &str,
    mut st: Statement,
    signer: &Signer,
    actor: &str,
    publish: bool,
) -> Result<String, Error> {
    let reference = git::reference("cert", ticket)?;
    if st._type != STATEMENT_TYPE
        || st.predicate_type != PREDICATE_TYPE
        || st.predicate.ticket != ticket
    {
        return Err(Error::new(
            "Statement type or ticket does not match.",
            "Use the statement v1 types and the run's ticket, then retry.",
        ));
    }
    let entries = read_chain(repo, ticket)?;
    check_entries(repo, ticket, &Verify::Unsigned, &entries)?;
    let parent = entries.last().map(|e| e.0.as_str());
    if let Some((commit, bytes)) = entries.last() {
        let last = statement::decode(commit, bytes)?;
        if closing(&last.predicate.step) {
            return Err(invalid(
                commit,
                "the run is already closed; start a new run for another change",
            ));
        }
    }
    st.predicate.previous = entries.last().map(|e| sha::digest(&e.1));
    let bytes = statement::encode(&st)?;
    let blob = git::blob(repo, &bytes)?;
    let tree = git::tree(
        repo,
        format!("100644 blob {blob}\tstatement.json\0").as_bytes(),
    )?;
    let commit = sign::commit(
        repo,
        &tree,
        parent,
        &format!("Record {}", st.predicate.step),
        signer,
        actor,
    )?;
    if actor == "person" && matches!(signer, Signer::Git) && !sign::signature_shaped(repo, &commit)?
    {
        return Err(Error::new(
            "The person approval does not carry one OpenPGP or SSH signature header.",
            "Use an OpenPGP or SSH signing key (gpg.format openpgp or ssh), then run approve again.",
        ));
    }
    git::update(repo, &reference, &commit, parent)?;
    // Local-only repositories retain their refs. Publication retry policy belongs
    // to the run lifecycle; never roll back a statement after a failed push.
    if publish
        && git::text(repo, &["remote"], &[])?
            .lines()
            .any(|r| r == "origin")
    {
        git::run(
            repo,
            &[
                "push",
                "--no-follow-tags",
                "--no-verify",
                "--",
                "origin",
                &format!("{reference}:{reference}"),
            ],
            &[],
        )
        .map_err(|e| {
            Error::new(
                e.message,
                format!(
                    "Fix the remote error, then run `git push origin {reference}:{reference}`."
                ),
            )
        })?;
    }
    Ok(commit)
}
