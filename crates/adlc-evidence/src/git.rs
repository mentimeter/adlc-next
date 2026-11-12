use crate::{Digest, Error};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

pub(crate) fn output(repo: &Path, args: &[&str], input: &[u8]) -> Result<Output, Error> {
    let object_read = matches!(
        args.first().copied(),
        Some("cat-file" | "ls-tree" | "show" | "rev-parse" | "merge-base" | "diff" | "patch-id")
    ) || args.first() == Some(&"-c") && args.contains(&"diff");
    let mut command = Command::new(if object_read && !cfg!(windows) {
        "/usr/bin/git"
    } else {
        "git"
    });
    if object_read {
        command
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.attributesFile=/dev/null",
            ]);
        if let Some(trace) = std::env::var_os("GIT_TRACE2_EVENT") {
            command.env("GIT_TRACE2_EVENT", trace);
        }
    }
    command
        .current_dir(repo)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if args.first() == Some(&"push") {
        command.env("GCM_INTERACTIVE", "never");
    }
    if args.first() == Some(&"push")
        && std::env::var_os("GIT_SSH_COMMAND").is_none()
        && std::env::var_os("GIT_SSH").is_none()
    {
        let configured = output(repo, &["config", "--get", "core.sshCommand"], &[])?;
        if configured.status.code() == Some(1) {
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        } else if !configured.status.success() {
            return Err(Error::new(
                "Cannot read core.sshCommand.",
                "Fix the git configuration, then retry the push.",
            ));
        }
    }
    let mut child = command.spawn().map_err(io_error)?;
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
                "-c",
                "core.quotePath=true",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--binary",
                "--text",
                "--submodule=short",
                "--ignore-submodules=none",
                "--full-index",
                "--diff-algorithm=myers",
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--inter-hunk-context=0",
                "--indent-heuristic",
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

#[cfg(test)]
#[path = "../tests/support/repo.rs"]
mod fixtures;

#[cfg(test)]
mod tests {
    use super::*;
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
}
