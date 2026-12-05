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

/// The SSH signature namespace of a signer delegation (contract §9.3, "Delegated run
/// signers"). A grant or a remote decision never verifies as a delegation, and a
/// delegation never as either of them.
pub const SIGNER_NAMESPACE: &str = "adlc-next-signer";

/// The namespaces that a listed key may have used for another file. A delegation
/// signature that verifies in one of them, but not in [`SIGNER_NAMESPACE`], is refused
/// as a wrong namespace, not as an unknown key.
const OTHER_NAMESPACES: [&str; 4] = [GRANT_NAMESPACE, REMOTE_NAMESPACE, "git", "file"];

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
    fn new() -> Result<Self, Error> {
        // scratch: allow: production code; a private folder for ssh-keygen's input files.
        let temp = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = temp.join(format!("adlc-ssh-{}-{stamp}-{attempt}", std::process::id()));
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

/// The outcome of the signature check of a signer delegation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignerSignature {
    /// The signature verifies, for the signer namespace, with the listed key at this index.
    Listed(usize),
    /// A listed key made the signature, but for another namespace.
    OtherNamespace,
    /// No listed key made the signature, or the signature is not valid.
    Unlisted,
    /// The list holds no usable key.
    NoKey,
}

/// Checks the SSH signature of a signer delegation against each of `keys` in turn, so
/// the caller learns which owner key signed. `repo` is only where the trusted `ssh-keygen`
/// lookup starts. An error means the check could not run.
pub fn check_signer_signature(
    repo: &Path,
    keys: &[String],
    delegation: &[u8],
    signature: &[u8],
) -> Result<SignerSignature, Error> {
    if !keys.iter().any(|key| key_fields(key).is_some()) {
        return Ok(SignerSignature::NoKey);
    }
    for (index, key) in keys.iter().enumerate() {
        if key_fields(key).is_none() {
            continue;
        }
        match verify_ssh_signature(
            repo,
            std::slice::from_ref(key),
            SIGNER_NAMESPACE,
            delegation,
            signature,
        ) {
            Ok(()) => return Ok(SignerSignature::Listed(index)),
            Err(SshFailure::Bad | SshFailure::NoKey) => {}
            Err(SshFailure::Other(error)) => return Err(error),
        }
    }
    for namespace in OTHER_NAMESPACES {
        match verify_ssh_signature(repo, keys, namespace, delegation, signature) {
            Ok(()) => return Ok(SignerSignature::OtherNamespace),
            Err(SshFailure::Bad | SshFailure::NoKey) => {}
            Err(SshFailure::Other(error)) => return Err(error),
        }
    }
    Ok(SignerSignature::Unlisted)
}

/// The SHA-256 fingerprint of an SSH public key line, as `ssh-keygen -l` prints it:
/// `SHA256:` and the unpadded base64 of the digest of the key blob. `None` for a line
/// that is not `<type> <base64>`.
pub fn ssh_fingerprint(key: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let fields = key_fields(key)?;
    let (_, data) = fields.split_once(' ')?;
    let blob = base64_decode(data)?;
    Some(format!(
        "SHA256:{}",
        base64_encode_unpadded(&Sha256::digest(&blob))
    ))
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with optional `=` padding. `None` for any other character.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let body = text.trim_end_matches('=');
    if text.len() - body.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in body.bytes() {
        let value = BASE64.iter().position(|b| *b == byte)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn base64_encode_unpadded(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(char::from(BASE64[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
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
    let program = crate::program::trusted_program("ssh-keygen", repo).map_err(SshFailure::Other)?;
    let cannot = || {
        SshFailure::Other(Error::new(
            "Cannot run ssh-keygen to check the signature.",
            "Install ssh-keygen outside the repository, then retry.",
        ))
    };
    let mut child = std::process::Command::new(&program.executable)
        .args(["-Y", "verify", "-I", PRINCIPAL, "-n", namespace, "-f"])
        .arg(&signers)
        .arg("-s")
        .arg(&sig)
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
    sign_file(repo, key, REMOTE_NAMESPACE, decision)
}

/// Signs a signer delegation with the SSH key at `key`, for the signer namespace. As for
/// [`sign_remote_decision`], ssh-keygen may ask the person for a passphrase.
pub fn sign_signer_delegation(
    repo: &Path,
    key: &Path,
    delegation: &[u8],
) -> Result<Vec<u8>, Error> {
    sign_file(repo, key, SIGNER_NAMESPACE, delegation)
}

/// Signs `decision` with the key at `key` for `namespace`.
fn sign_file(repo: &Path, key: &Path, namespace: &str, decision: &[u8]) -> Result<Vec<u8>, Error> {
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
    let program = crate::program::trusted_program("ssh-keygen", repo)?;
    let status = std::process::Command::new(&program.executable)
        .args(["-Y", "sign", "-n", namespace, "-f"])
        .arg(&key)
        .arg(&file)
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
/// `signer` with `Adlc-Actor: person` and `Adlc-Approval-Source: terminal`. It sets
/// `refs/adlc/grants/<id>`, and `refs/adlc/grants/standing` when `standing`, then pushes
/// the grant ref to origin when the clone has one. Returns the commit.
pub fn write_grant(
    repo: &Path,
    id: &str,
    grant: &[u8],
    signer: &crate::Signer,
    standing: bool,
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
        Some(crate::ApprovalSource::Terminal),
        None,
    )?;
    if matches!(signer, crate::Signer::Git) && !crate::sign::signature_shaped(repo, &commit)? {
        return Err(Error::new(
            "The grant does not carry one OpenPGP or SSH signature header.",
            "Use an OpenPGP or SSH signing key (gpg.format openpgp or ssh), then run adlc-next grant again.",
        ));
    }
    crate::git::update(repo, &reference, &commit, None)?;
    if standing {
        crate::git::run(repo, &["update-ref", STANDING_GRANT_REF, &commit], &[])?;
    }
    let publisher = crate::program::Publisher::new(repo)?;
    if publisher
        .text(&["remote"])?
        .lines()
        .any(|remote| remote == "origin")
    {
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
            "Run adlc-next grant again in a terminal.",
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
            "Run adlc-next grant again in a terminal, then start a new run with it.",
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
    use super::{base64_decode, base64_encode_unpadded, key_fields, ssh_fingerprint};

    #[test]
    fn base64_round_trips_and_refuses_other_characters() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            let text = base64_encode_unpadded(bytes);
            assert_eq!(base64_decode(&text).as_deref(), Some(bytes), "{text}");
        }
        assert_eq!(base64_encode_unpadded(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode_unpadded(b"fo"), "Zm8");
        assert_eq!(base64_decode("Zm8=").as_deref(), Some(&b"fo"[..]));
        assert_eq!(base64_decode("Zm8==="), None);
        assert_eq!(base64_decode("Zm-8"), None);
    }

    #[test]
    fn a_fingerprint_matches_ssh_keygen() {
        let scratch = super::Scratch::new().unwrap();
        let key = scratch.0.join("key");
        let Some(made) = adlc_conformance::test_env::ssh_keygen(
            "a_fingerprint_matches_ssh_keygen",
            std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
                .arg(&key),
        ) else {
            return;
        };
        assert!(made.status.success(), "{made:?}");
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        let listed = std::process::Command::new("ssh-keygen")
            .args(["-l", "-E", "sha256", "-f"])
            .arg(key.with_extension("pub"))
            .output()
            .unwrap();
        let listed = String::from_utf8(listed.stdout).unwrap();
        let expected = listed.split_whitespace().nth(1).unwrap();
        assert_eq!(ssh_fingerprint(public.trim()).as_deref(), Some(expected));
        assert_eq!(ssh_fingerprint("ssh-ed25519"), None);
    }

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
