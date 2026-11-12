use crate::{Digest, Error};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

pub(crate) fn output(repo: &Path, args: &[&str], input: &[u8]) -> Result<Output, Error> {
    let mut child = Command::new("git")
        .current_dir(repo)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_error)?;
    let written = child.stdin.take().expect("piped stdin").write_all(input);
    let out = child.wait_with_output().map_err(io_error)?;
    // Prefer git's explanation if it exited before reading all input.
    if out.status.success() {
        written.map_err(io_error)?;
    }
    Ok(out)
}

fn io_error(e: std::io::Error) -> Error {
    Error::new(
        format!("Cannot run git: {e}."),
        "Check that git is installed and the repository is writable, then retry.",
    )
}

pub(crate) fn run(repo: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
    let out = output(repo, args, input)?;
    if !out.status.success() {
        return Err(Error::new(
            format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or(""),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Fix the git error above, then retry the operation.",
        ));
    }
    Ok(out.stdout)
}

pub(crate) fn text(repo: &Path, args: &[&str], input: &[u8]) -> Result<String, Error> {
    let bytes = run(repo, args, input)?;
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

pub(crate) fn resolve(repo: &Path, reference: &str) -> Result<Option<String>, Error> {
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

pub(crate) fn update(
    repo: &Path,
    reference: &str,
    new: &str,
    old: Option<&str>,
) -> Result<(), Error> {
    run(
        repo,
        &["update-ref", reference, new, old.unwrap_or("")],
        &[],
    )?;
    Ok(())
}

pub(crate) fn blob(repo: &Path, bytes: &[u8]) -> Result<String, Error> {
    text(repo, &["hash-object", "-w", "--stdin"], bytes)
}

pub(crate) fn tree(repo: &Path, entries: &[u8]) -> Result<String, Error> {
    text(repo, &["mktree", "-z"], entries)
}

/// Binds the statement to a commit, its tree and the stable merge-base diff.
pub fn subject(repo: &Path, head: &str, base: Option<&str>) -> Result<Digest, Error> {
    let commit = text(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{head}^{{commit}}"),
        ],
        &[],
    )?;
    let tree = text(repo, &["rev-parse", &format!("{commit}^{{tree}}")], &[])?;
    let patch_id = if let Some(base) = base {
        let base = text(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
            &[],
        )?;
        let merge_base = text(repo, &["merge-base", &base, &commit], &[])?;
        let diff = run(
            repo,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--binary",
                "--full-index",
                "--diff-algorithm=myers",
                "--unified=3",
                &merge_base,
                &commit,
                "--",
            ],
            &[],
        )?;
        let id = text(repo, &["patch-id", "--stable"], &diff)?;
        id.split_whitespace().next().map(str::to_string)
    } else {
        None
    };
    Ok(Digest {
        git_commit: commit,
        git_tree: tree,
        patch_id,
    })
}
