//! The signature check of a run grant (contract §12, "Run grants").
//!
//! A grant key signs the grant file with `ssh-keygen -Y sign -n adlc-next-grant`. The
//! check accepts only a signature by one of the listed public keys, for that namespace.
use crate::Error;
use std::path::{Path, PathBuf};

/// The SSH signature namespace of a grant. A signature for another use does not verify.
pub const GRANT_NAMESPACE: &str = "adlc-next-grant";

/// The SSH signature namespace of a remote decision (contract §7.2, "Remote decisions").
/// A grant signature never verifies as a decision, and a decision never as a grant.
pub const REMOTE_NAMESPACE: &str = "adlc-next-remote";

/// The principal that the allowed-signers file gives every grant key.
const PRINCIPAL: &str = "adlc-next-grant";

/// The `<type> <base64>` part of a listed key. A comment is data, never part of the key.
fn key_fields(key: &str) -> Option<String> {
    let fields: Vec<&str> = key.split_whitespace().take(2).collect();
    (fields.len() == 2
        && fields[0]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '@'))
        && fields[1]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')))
    .then(|| fields.join(" "))
}

/// A private folder that is removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    fn new() -> Result<Self, Error> {
        // scratch: allow: production code; a private folder for ssh-keygen's input files.
        let temp = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = temp.join(format!("adlc-ssh-{}-{stamp}-{attempt}", std::process::id()));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        Err(Error::new(
            "Cannot create a private folder for the SSH signature check.",
            "Make the system temporary folder writable, then retry.",
        ))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Checks that `signature` is an SSH signature of `grant` by one of `keys`, for the
/// grant namespace. `repo` is only where the trusted `ssh-keygen` lookup starts.
pub fn verify_grant_signature(
    repo: &Path,
    keys: &[String],
    grant: &[u8],
    signature: &[u8],
) -> Result<(), Error> {
    verify_ssh_signature(repo, keys, GRANT_NAMESPACE, grant, signature).map_err(|failure| {
        match failure {
            SshFailure::NoKey => Error::new(
                "The base policy lists no usable grant key (humanGates.grantKeys).",
                "Ask a maintainer to add the grant key's SSH public key to humanGates.grantKeys on the default branch, then start a new run.",
            ),
            SshFailure::Bad => Error::new(
                "The grant signature does not verify with a key in humanGates.grantKeys.",
                format!(
                    "Sign the grant file with a listed grant key: ssh-keygen -Y sign -n {GRANT_NAMESPACE} -f <key> <grant file>. Then start a new run."
                ),
            ),
            SshFailure::Other(error) => error,
        }
    })
}

/// Checks that `signature` is an SSH signature of `decision` by one of `keys`, for the
/// remote decision namespace. `repo` is only where the trusted `ssh-keygen` lookup starts.
pub fn verify_remote_signature(
    repo: &Path,
    keys: &[String],
    decision: &[u8],
    signature: &[u8],
) -> Result<(), Error> {
    verify_ssh_signature(repo, keys, REMOTE_NAMESPACE, decision, signature).map_err(|failure| {
        match failure {
            SshFailure::NoKey => Error::new(
                "The run base lists no usable owner key (humanGates.grantKeys).",
                "Ask a maintainer to add the owner's SSH public key to humanGates.grantKeys on the default branch, then start a new run.",
            ),
            SshFailure::Bad => Error::new(
                "The remote decision's signature does not verify with a key in humanGates.grantKeys.",
                "Sign the decision again with a listed key: adlc-next approve, stop or archive with --remote.",
            ),
            SshFailure::Other(error) => error,
        }
    })
}

enum SshFailure {
    NoKey,
    Bad,
    Other(Error),
}

fn verify_ssh_signature(
    repo: &Path,
    keys: &[String],
    namespace: &str,
    data: &[u8],
    signature: &[u8],
) -> Result<(), SshFailure> {
    let allowed: Vec<String> = keys.iter().filter_map(|key| key_fields(key)).collect();
    if allowed.is_empty() {
        return Err(SshFailure::NoKey);
    }
    let scratch = Scratch::new().map_err(SshFailure::Other)?;
    let signers = scratch.0.join("allowed_signers");
    let sig = scratch.0.join("data.sig");
    let lines: String = allowed
        .iter()
        .map(|key| format!("{PRINCIPAL} namespaces=\"{namespace}\" {key}\n"))
        .collect();
    let io = |_| {
        SshFailure::Other(Error::new(
            "Cannot write the signature check's input files.",
            "Make the system temporary folder writable, then retry.",
        ))
    };
    std::fs::write(&signers, lines).map_err(io)?;
    std::fs::write(&sig, signature).map_err(io)?;
    let program = crate::sign::signing_ssh_keygen(repo).map_err(SshFailure::Other)?;
    let cannot = || {
        SshFailure::Other(Error::new(
            "Cannot run ssh-keygen to check the signature.",
            "Install ssh-keygen outside the repository, then retry.",
        ))
    };
    let mut child = std::process::Command::new(&program.executable)
        .args(["-Y", "verify", "-I", PRINCIPAL, "-n", namespace, "-f"])
        .arg(crate::sign::ssh_path(&signers))
        .arg("-s")
        .arg(crate::sign::ssh_path(&sig))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| cannot())?;
    if let Some(mut stdin) = child.stdin.take() {
        // A failed write shows as a failed check below.
        let _ = std::io::Write::write_all(&mut stdin, data);
    }
    let status = child.wait().map_err(|_| cannot())?;
    if !status.success() {
        return Err(SshFailure::Bad);
    }
    Ok(())
}

/// Signs `decision` with the SSH key at `key`, for the remote decision namespace. The
/// key may be a private key, or a public key whose private half an SSH agent holds.
/// Returns the armored signature. ssh-keygen may ask the person for a passphrase.
pub fn sign_remote_decision(repo: &Path, key: &Path, decision: &[u8]) -> Result<Vec<u8>, Error> {
    let scratch = Scratch::new()?;
    let file = scratch.0.join("decision.json");
    std::fs::write(&file, decision).map_err(|_| {
        Error::new(
            "Cannot write the decision to sign.",
            "Make the system temporary folder writable, then retry.",
        )
    })?;
    // The key is a path to an existing file, given as an absolute path, so ssh-keygen
    // never reads it as an option. No shell reads any argument.
    let key = std::fs::canonicalize(key)
        .ok()
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            Error::new(
                format!("The key {} is not a readable file.", key.display()),
                "Pass --key with the path of your SSH key, then retry.",
            )
        })?;
    let program = crate::sign::signing_ssh_keygen(repo)?;
    let status = std::process::Command::new(&program.executable)
        .args(["-Y", "sign", "-n", REMOTE_NAMESPACE, "-f"])
        .arg(crate::sign::ssh_path(&key))
        .arg(crate::sign::ssh_path(&file))
        // A page click has no person at stdin, and serve's stdin carries requests. A key
        // passphrase is read from the terminal, not from stdin.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|_| {
            Error::new(
                "Cannot run ssh-keygen to sign the decision.",
                "Install ssh-keygen outside the repository, then retry.",
            )
        })?;
    let signature = scratch.0.join("decision.json.sig");
    if !status.success() {
        return Err(Error::new(
            "ssh-keygen did not sign the decision.",
            "Check the key path given with --key, and that its private key or an SSH agent is available, then retry.",
        ));
    }
    std::fs::read(&signature).map_err(|_| {
        Error::new(
            "Cannot read the signature that ssh-keygen wrote.",
            "Make the system temporary folder readable, then retry.",
        )
    })
}

/// The ref of a terminal grant.
pub fn grant_ref(id: &str) -> Result<String, Error> {
    crate::git::reference("grants", id)
}

/// The ref that names a person's standing grant in this clone.
pub const STANDING_GRANT_REF: &str = "refs/adlc/grants/standing";

/// The file that holds the grant in a terminal grant's commit.
const GRANT_FILE: &str = "grant.json";

/// Writes a terminal grant: a commit whose tree holds `grant` as `grant.json`, signed by
/// `signer` with `Adlc-Actor: person` and `Adlc-Approval-Source: <source>`: `terminal`, or
/// `chat` for a grant from the core's page. It sets
/// `refs/adlc/grants/<id>`, and `refs/adlc/grants/standing` when `standing`, then pushes
/// the grant ref to origin when the clone has one. Returns the commit.
pub fn write_grant(
    repo: &Path,
    id: &str,
    grant: &[u8],
    signer: &crate::Signer,
    standing: bool,
    source: crate::ApprovalSource,
) -> Result<String, Error> {
    let reference = grant_ref(id)?;
    let blob = crate::git::blob(repo, grant)?;
    let tree = crate::git::tree(
        repo,
        format!("100644 blob {blob}\t{GRANT_FILE}\0").as_bytes(),
    )?;
    let commit = crate::sign::commit(
        repo,
        &tree,
        None,
        &format!("Grant {id}"),
        signer,
        "person",
        Some(source),
        None,
    )?;
    if matches!(signer, crate::Signer::Git) && !crate::sign::signature_shaped(repo, &commit)? {
        return Err(Error::new(
            "The grant does not carry one OpenPGP or SSH signature header.",
            "Use an OpenPGP or SSH signing key (gpg.format openpgp or ssh), then sign the grant again on the core's page in an OpenCode chat (confirm kind grant) or with adlc-next grant.",
        ));
    }
    crate::git::update(repo, &reference, &commit, None)?;
    if standing {
        crate::git::run(repo, &["update-ref", STANDING_GRANT_REF, &commit], &[])?;
    }
    let publisher = crate::program::Publisher::new(repo)?;
    if publisher.has_origin()? {
        crate::evidence::push_grant(&publisher, &reference)?;
    }
    Ok(commit)
}

/// A terminal grant read from a ref: its commit, the commit's raw bytes and the grant file.
pub struct StoredGrant {
    pub commit: String,
    pub raw: Vec<u8>,
    pub grant: Vec<u8>,
}

/// Reads the terminal grant that `reference` names. `None` when the ref is missing.
pub fn read_grant(repo: &Path, reference: &str) -> Result<Option<StoredGrant>, Error> {
    let Some(commit) = crate::git::resolve(repo, reference)? else {
        return Ok(None);
    };
    let raw = crate::git::commit(repo, &commit)?;
    let grant = crate::git::run(
        repo,
        &["cat-file", "blob", &format!("{commit}:{GRANT_FILE}")],
        &[],
    )?;
    let checked = grant_commit(repo, &raw, &grant)?;
    if checked != commit {
        return Err(Error::new(
            "The grant commit does not hash to its ref.",
            "Sign the grant again on the core's page in an OpenCode chat (confirm kind grant), or with adlc-next grant in a terminal.",
        ));
    }
    Ok(Some(StoredGrant { commit, raw, grant }))
}

/// Checks that the raw commit `raw` holds `grant` as its only file and carries exactly one
/// `Adlc-Actor: person` trailer. Returns the commit id. It reads no object from the
/// repository: the gate checks a grant that the closing statement carries.
pub fn grant_commit(repo: &Path, raw: &[u8], grant: &[u8]) -> Result<String, Error> {
    let invalid = |what: &str| {
        Error::new(
            format!("The terminal grant's commit {what}."),
            "Sign the grant again on the core's page in an OpenCode chat (confirm kind grant), or with adlc-next grant in a terminal, then start a new run with it.",
        )
    };
    let blob = crate::git::text(repo, &["hash-object", "--stdin"], grant)?;
    let blob_bytes = hex_bytes(&blob).ok_or_else(|| invalid("names an invalid object id"))?;
    let mut entry = format!("100644 {GRANT_FILE}\0").into_bytes();
    entry.extend_from_slice(&blob_bytes);
    let tree = crate::git::text(repo, &["hash-object", "-t", "tree", "--stdin"], &entry)?;
    let text = String::from_utf8_lossy(raw);
    let header = text.split("\n\n").next().unwrap_or_default();
    if header.lines().next() != Some(format!("tree {tree}").as_str()) {
        return Err(invalid("does not hold the grant file"));
    }
    if header.lines().any(|line| line.starts_with("parent ")) {
        return Err(invalid("has a parent"));
    }
    let message = text.split_once("\n\n").map_or("", |(_, message)| message);
    let actors: Vec<&str> = message
        .lines()
        .filter_map(|line| line.strip_prefix("Adlc-Actor: "))
        .collect();
    if actors != ["person"] {
        return Err(invalid("is not a person's"));
    }
    crate::git::text(repo, &["hash-object", "-t", "commit", "--stdin"], raw)
}

fn hex_bytes(hex: &str) -> Option<Vec<u8>> {
    (hex.len().is_multiple_of(2) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| {
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
                .collect()
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::key_fields;

    #[test]
    fn a_listed_key_keeps_its_type_and_data_and_drops_the_comment() {
        let data = ["AAAA", "C3NzaC1lZDI1NTE5"].concat();
        assert_eq!(
            key_fields(&format!("ssh-ed25519 {data} grant key")),
            Some(format!("ssh-ed25519 {data}"))
        );
        assert_eq!(key_fields("ssh-ed25519"), None);
        assert_eq!(key_fields("ssh-ed25519 bad\"data"), None);
        assert_eq!(
            key_fields("cert-authority,principals=\"x\" ssh-ed25519"),
            None
        );
    }
}
