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
        let ssh = raw
            .split(|b| *b == b'\n')
            .take_while(|line| !line.is_empty())
            .any(|line| line == b"gpgsig -----BEGIN SSH SIGNATURE-----");
        if !ssh {
            return Err(Error::new(
                format!("Commit {commit} does not carry an SSH signature."),
                "Sign the statement with an SSH key from the allowed signers file, then check the chain again.",
            ));
        }
    }
    Ok(())
}
