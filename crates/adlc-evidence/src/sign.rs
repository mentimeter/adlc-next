use crate::{Error, Signer, Verify, git};
use std::path::Path;

// Forward slashes work in Git for Windows config and avoid config backslash escapes.
fn config_path(path: &Path) -> String {
    if cfg!(windows) {
        path.to_string_lossy().replace('\\', "/")
    } else {
        path.to_string_lossy().into_owned()
    }
}

pub(crate) fn commit(
    repo: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
    signer: &Signer,
    actor: &str,
) -> Result<String, Error> {
    let mode = match signer {
        Signer::Unsigned => "unsigned",
        Signer::Git => "git",
    };
    let mut args = vec!["commit-tree", tree];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    args.push(match signer {
        Signer::Unsigned => "--no-gpg-sign",
        Signer::Git => "-S",
    });
    let message = format!("{message}\n\nAdlc-Actor: {actor}\nAdlc-Signer: {mode}\n");
    args.extend(["-F", "-"]);
    git::text(repo, &args, message.as_bytes()).map_err(|error| {
        let missing_identity = [
            "Author identity unknown",
            "Committer identity unknown",
            "unable to auto-detect email address",
            "empty ident name",
            "empty ident email",
        ]
        .iter()
        .any(|message| error.message.contains(message));
        if missing_identity {
            let next = "Set your identity for this repository with `git config user.name \"Your Name\"` \
                        and `git config user.email \"you@example.com\"`, then retry the step.";
            Error::new(error.message, next)
        } else {
            match signer {
                Signer::Unsigned => error,
                Signer::Git => Error::new(error.message, "Set git user.signingkey and gpg.format for your GPG or SSH key, or set signing.mode to unsigned in .adlc/config.json, then retry."),
            }
        }
    })
}

/// Reads only commit headers: a trailer or statement field is not a signature.
pub fn has_signature(repo: &Path, commit: &str) -> Result<bool, Error> {
    let raw = git::run(repo, &["cat-file", "commit", commit], &[])?;
    Ok(raw
        .split(|b| *b == b'\n')
        .take_while(|line| !line.is_empty())
        .any(|line| line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 ")))
}

/// Local approval checks only signature shape. Only the host verifies identity.
pub fn signature_shaped(repo: &Path, commit: &str) -> Result<bool, Error> {
    let raw = git::run(repo, &["cat-file", "commit", commit], &[])?;
    let format = git::text(repo, &["rev-parse", "--show-object-format"], &[])?;
    let expected = match format.as_str() {
        "sha1" => b"gpgsig".as_slice(),
        "sha256" => b"gpgsig-sha256".as_slice(),
        _ => {
            return Err(Error::new(
                format!("Cannot check signatures for object format {format}."),
                "Use a SHA-1 or SHA-256 repository, then check the approval again.",
            ));
        }
    };
    Ok(signature_header(&raw, expected))
}

/// Exactly one signature header of the expected format, starting with PGP or SSH armor.
/// This does not verify a signature or accept a header found in the message.
pub fn signature_header(raw: &[u8], expected: &[u8]) -> bool {
    let Some(value) = signature_value(raw, expected) else {
        return false;
    };
    ["PGP", "SSH"].iter().any(|kind| {
        let armor = format!("-----{} {kind} {}-----", "BEGIN", "SIGNATURE");
        value.split(|b| *b == b'\n').next() == Some(armor.as_bytes())
    })
}

/// Exactly one actor trailer is required; ambiguous or missing actors are runs.
pub fn actor(repo: &Path, commit: &str) -> Result<String, Error> {
    let message = git::run(repo, &["show", "-s", "--format=%B", commit], &[])?;
    let text = String::from_utf8_lossy(&message);
    let values: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("Adlc-Actor: "))
        .collect();
    Ok(if values == ["person"] {
        "person"
    } else {
        "run"
    }
    .into())
}

pub(crate) fn verify(repo: &Path, commit: &str, verify: &Verify) -> Result<(), Error> {
    if let Verify::AllowedSigners(file) = verify {
        let config = format!("gpg.ssh.allowedSignersFile={}", config_path(file));
        let raw = git::run(repo, &["cat-file", "commit", commit], &[])?;
        let format = git::text(repo, &["rev-parse", "--show-object-format"], &[])?;
        let expected = match format.as_str() {
            "sha1" => b"gpgsig".as_slice(),
            "sha256" => b"gpgsig-sha256".as_slice(),
            _ => {
                return Err(Error::new(
                    format!("Cannot check signatures for object format {format}."),
                    "Use a SHA-1 or SHA-256 repository, then check the chain again.",
                ));
            }
        };
        if !ssh_header(&raw, expected) {
            return Err(Error::new(
                format!(
                    "Commit {commit} must carry exactly one SSH signature header for {format}."
                ),
                "Sign the statement with an SSH key from the allowed signers file, then check the chain again.",
            ));
        }
        let program = crate::program::trusted_program("ssh-keygen", repo)?;
        let temp = std::env::temp_dir();
        let output = crate::git_read_command(repo)?
            // Git writes the SSH signature to a temporary file before checking it.
            .env("TMPDIR", &temp)
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .args([
                "-c",
                "gpg.format=ssh",
                "-c",
                &config,
                "-c",
                &format!("gpg.ssh.program={}", config_path(&program.executable)),
                "-c",
                "gpg.ssh.revocationFile=",
                "verify-commit",
                commit,
            ])
            .output()
            .map_err(|_| {
                Error::new(
                    "Cannot run git to verify the SSH signature.",
                    "Install git and ssh-keygen outside the repository, then retry verification.",
                )
            })?;
        if !output.status.success() {
            return Err(Error::new(
                format!(
                    "Signature check failed for commit {commit}: {}",
                    String::from_utf8_lossy(&output.stderr)
                ),
                "Restore the original signed statement, or ask its author to certify the change again.",
            ));
        }
    }
    Ok(())
}

fn ssh_header(raw: &[u8], expected: &[u8]) -> bool {
    signature_value(raw, expected).is_some_and(|value| {
        value.split(|b| *b == b'\n').next() == Some(b"-----BEGIN SSH SIGNATURE-----".as_slice())
    })
}

fn signature_value(raw: &[u8], expected: &[u8]) -> Option<Vec<u8>> {
    let mut signatures: Vec<(&[u8], Vec<u8>)> = Vec::new();
    let mut in_signature = false;
    for line in raw
        .split(|b| *b == b'\n')
        .take_while(|line| !line.is_empty())
    {
        if let Some(continuation) = line.strip_prefix(b" ") {
            if in_signature {
                let (_, value) = signatures.last_mut().expect("signature header");
                value.push(b'\n');
                value.extend_from_slice(continuation);
            }
            continue;
        }
        let separator = line.iter().position(|b| *b == b' ').unwrap_or(line.len());
        let name = &line[..separator];
        in_signature = matches!(name, b"gpgsig" | b"gpgsig-sha256");
        if in_signature {
            signatures.push((name, line.get(separator + 1..).unwrap_or_default().to_vec()));
        }
    }
    if signatures.len() != 1 {
        return None;
    }
    let (name, value) = signatures.pop().expect("one signature header");
    (name == expected).then_some(value)
}
