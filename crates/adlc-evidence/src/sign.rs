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
) -> Result<String, Error> {
    let (config, mode) = match signer {
        Signer::Unsigned => (vec![], "unsigned"),
        Signer::LocalKey { key } => (
            vec![
                "-c".to_string(),
                "gpg.format=ssh".into(),
                "-c".into(),
                format!("user.signingkey={}", config_path(key)),
            ],
            "local-key",
        ),
    };
    let mut args: Vec<&str> = config.iter().map(String::as_str).collect();
    args.extend(["commit-tree", tree]);
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    args.push(match signer {
        Signer::Unsigned => "--no-gpg-sign",
        Signer::LocalKey { .. } => "-S",
    });
    let message = format!("{message}\n\nAdlc-Signer: {mode}\n");
    args.extend(["-F", "-"]);
    git::text(repo, &args, message.as_bytes())
}

pub(crate) fn verify(repo: &Path, commit: &str, verify: &Verify) -> Result<(), Error> {
    if let Verify::AllowedSigners(file) = verify {
        let config = format!("gpg.ssh.allowedSignersFile={}", config_path(file));
        git::run(repo, &["-c", "gpg.format=ssh", "-c", &config, "verify-commit", commit], &[])
            .map_err(|e| Error::new(format!("Signature check failed for commit {commit}: {}", e.message), "Restore the original signed statement, or ask its author to certify the change again."))?;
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
    }
    Ok(())
}

fn ssh_header(raw: &[u8], expected: &[u8]) -> bool {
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
    matches!(signatures.as_slice(), [(name, value)] if *name == expected
        && value.split(|b| *b == b'\n').next() == Some(b"-----BEGIN SSH SIGNATURE-----".as_slice()))
}
