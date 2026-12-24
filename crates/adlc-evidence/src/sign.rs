use crate::{Error, Signer, Verify, git};
use std::path::Path;

// Forward slashes work in Git for Windows config and avoid config backslash escapes.
fn config_path(path: &Path) -> String {
    if cfg!(windows) {
        windows_path(path)
    } else {
        path.to_string_lossy().into_owned()
    }
}

/// MSYS tools need normal drive/UNC paths, not Rust's canonical verbatim prefix.
pub fn windows_path(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    if let Some(path) = path.strip_prefix("//?/UNC/") {
        format!("//{path}")
    } else {
        path.strip_prefix("//?/").unwrap_or(&path).into()
    }
}

/// The `ssh-keygen` program that signs evidence. On Windows prefer Git for Windows' MSYS
/// `ssh-keygen`, as verification does: it matches Git's signing protocol. Fall back to the
/// trusted program on PATH.
pub(crate) fn signing_ssh_keygen(repo: &Path) -> Result<crate::program::TrustedProgram, Error> {
    #[cfg(unix)]
    {
        crate::program::trusted_program("ssh-keygen", repo)
    }
    #[cfg(not(unix))]
    {
        let bundled = crate::git_read_command(repo)
            .ok()
            .and_then(|git| crate::program::bundled_ssh_keygen(repo, Path::new(git.get_program())));
        bundled.map_or_else(|| crate::program::trusted_program("ssh-keygen", repo), Ok)
    }
}

/// A path that an `ssh-keygen` operand names. On Windows MSYS `ssh-keygen` needs a plain path,
/// not Rust's `\\?\` verbatim form.
pub(crate) fn ssh_path(path: &Path) -> std::path::PathBuf {
    if cfg!(windows) {
        std::path::PathBuf::from(windows_path(path))
    } else {
        path.to_path_buf()
    }
}

#[cfg(any(not(unix), test))]
fn windows_verifier_environment(
    command: &mut std::process::Command,
    program: &Path,
) -> Result<(), Error> {
    let path = command
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then(|| value.map(std::ffi::OsStr::to_os_string)))
        .flatten()
        .unwrap_or_default();
    let folder = program.parent().expect("resolved verifier has a parent");
    let path = std::env::join_paths(
        std::iter::once(std::path::PathBuf::from(windows_path(folder)))
            .chain(std::env::split_paths(&path)),
    ).map_err(|_| Error::new("Cannot set the SSH verifier's PATH.", "Install Git and ssh-keygen in folders that can be added to PATH, then retry verification."))?;
    command.env("PATH", path);
    for key in ["HOME", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    Ok(())
}

fn verification_error(commit: &str, program: &Path, output: &std::process::Output) -> Error {
    let code = output
        .status
        .code()
        .map_or_else(|| "none".into(), |code| code.to_string());
    let message = format!(
        "Signature check failed for commit {commit} (exit code {code}, {}; ssh-keygen {}):\nstdout: {}\nstderr: {}",
        output.status,
        program.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let known = crate::scrub::known_from_env();
    Error::new(
        crate::scrub(
            &message,
            &known.iter().map(String::as_str).collect::<Vec<_>>(),
        ),
        "Restore the original signed statement, or ask its author to certify the change again.",
    )
}

/// Where a person approved a plan: in a terminal, or in the harness chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalSource {
    Terminal,
    Chat,
    /// A signed decision from another machine (contract §7.2, "Remote decisions").
    Remote,
    /// The harness's native question prompt, bound by a one-time code, where the trusted
    /// base allows it (contract §8, "Plan approval through the prompt").
    Prompt,
}

impl ApprovalSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Chat => "chat",
            Self::Remote => "remote",
            Self::Prompt => "prompt",
        }
    }
}

/// Who decided for a `policy` actor (contract §9.3): the rules, the model approver after
/// them, or the GitHub author of a retroactive run's pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approver {
    /// The rules of the human gate policy.
    Rules,
    /// The model approver, after the rules, for a gate that a person's grant opens.
    Model,
    /// The GitHub author of a retroactive run's pull request, settled automatically. It
    /// settles only the plan approval of a retroactive run, and the gate checks the author
    /// against the host.
    Github,
}

impl Approver {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Model => "model",
            Self::Github => "github",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Rules, Self::Model, Self::Github]
            .into_iter()
            .find(|approver| approver.as_str() == text)
    }
}

/// The next action when the person's own git signer fails on a write that cannot fall back
/// to unsigned, such as a grant (contract §12, "Signing"). Both fixes change settings beyond
/// this run, so the owner chooses; the agent changes neither.
const GIT_SIGNING_NEXT: &str = "Git signing failed. Do not change git config or .adlc/config.json yourself. Ask the owner to choose one fix, then retry: (1) The owner sets user.signingkey and gpg.format for a GPG or SSH key that can sign on this machine. In the global git config this affects all of the owner's repositories. In the clone's git config it affects every worktree of the clone, because linked worktrees share one config. (2) The owner sets signing.mode to unsigned in .adlc/config.json and commits it. This affects every run of every person in the repository, and the gate reports unsigned statements as unsigned, never certified.";

/// The trailer of a statement that the core wrote unsigned because git could not sign it
/// (contract §12, "Signing").
const FALLBACK_TRAILER: &str = "Adlc-Signing-Fallback: git";

thread_local! {
    /// Whether a git signing failure made the core write a statement unsigned in this request.
    static FELL_BACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a statement of this request fell back to unsigned because git could not sign it.
/// Clears the mark, so the caller tells the owner once.
pub fn take_signing_fallback() -> bool {
    FELL_BACK.with(|cell| cell.replace(false))
}

/// Whether `commit` is a statement that the core wrote unsigned because git could not sign.
pub fn signing_fell_back(repo: &Path, commit: &str) -> Result<bool, Error> {
    let message = match crate::memo::message(repo, commit) {
        Some(Ok(Some(message))) => message,
        Some(Err(error)) => return Err(error),
        _ => git::uncached(repo, &["show", "-s", "--format=%B", commit], &[])?,
    };
    Ok(String::from_utf8_lossy(&message)
        .lines()
        .any(|line| line == FALLBACK_TRAILER))
}

/// Whether `commit` carries the signature that git signing gives, or fell back to unsigned
/// because git could not sign. Local checks of git-signed approvals accept both; the gate
/// reports the second as `unsigned`.
pub fn signed_or_fell_back(repo: &Path, commit: &str) -> Result<bool, Error> {
    Ok(signature_shaped(repo, commit)? || signing_fell_back(repo, commit)?)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn commit(
    repo: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
    signer: &Signer,
    actor: &str,
    source: Option<ApprovalSource>,
    approver: Option<Approver>,
) -> Result<String, Error> {
    write(
        repo, tree, parent, message, signer, actor, source, approver, false,
    )
}

/// Writes a statement commit like [`commit`]. When git cannot sign with the person's own
/// signer, it writes the commit unsigned with the fallback trailer. With `fell_back` set,
/// an earlier statement of the chain fell back already, so it writes unsigned at once
/// (contract §12, "Signing").
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_or_unsigned(
    repo: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
    signer: &Signer,
    actor: &str,
    source: Option<ApprovalSource>,
    approver: Option<Approver>,
    fell_back: bool,
) -> Result<String, Error> {
    if !matches!(signer, Signer::Git) {
        return commit(repo, tree, parent, message, signer, actor, source, approver);
    }
    let unsigned = || {
        write(
            repo,
            tree,
            parent,
            message,
            &Signer::Unsigned,
            actor,
            source,
            approver,
            true,
        )
    };
    if fell_back {
        return unsigned();
    }
    match commit(repo, tree, parent, message, signer, actor, source, approver) {
        Err(error) if error.next == GIT_SIGNING_NEXT => {
            let commit = unsigned()?;
            FELL_BACK.with(|cell| cell.set(true));
            Ok(commit)
        }
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
fn write(
    repo: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
    signer: &Signer,
    actor: &str,
    source: Option<ApprovalSource>,
    approver: Option<Approver>,
    fallback: bool,
) -> Result<String, Error> {
    let mode = match signer {
        Signer::Unsigned => "unsigned",
        Signer::Git => "git",
        Signer::Eval { .. } => "eval",
        Signer::RunKey { .. } => "run-key",
    };
    let source = source.map_or(String::new(), |source| {
        format!("Adlc-Approval-Source: {}\n", source.as_str())
    });
    let source = match approver {
        Some(approver) => format!("{source}Adlc-Approver: {}\n", approver.as_str()),
        None => source,
    };
    let mut args = vec!["commit-tree", tree];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    let key;
    let ssh;
    let run_ssh;
    let run_signing_key;
    if let Signer::Eval { key: eval_key } = signer {
        args.splice(
            0..0,
            [
                "-c",
                "user.name=adlc-next eval",
                "-c",
                "user.email=eval@adlc-next.invalid",
                "-c",
                "gpg.format=ssh",
            ],
        );
        if let Some(path) = eval_key {
            eval_key_path(path)?;
            let program = signing_ssh_keygen(repo)?;
            ssh = format!("gpg.ssh.program={}", config_path(&program.executable));
            args.splice(0..0, ["-c", &ssh]);
            key = format!("user.signingkey={}", config_path(path));
            args.splice(0..0, ["-c", &key]);
        }
    }
    if let Signer::RunKey { key: run_key } = signer {
        eval_key_path(run_key)?;
        let program = signing_ssh_keygen(repo)?;
        run_ssh = format!("gpg.ssh.program={}", config_path(&program.executable));
        run_signing_key = format!("user.signingkey={}", config_path(run_key));
        args.splice(
            0..0,
            [
                "-c",
                "gpg.format=ssh",
                "-c",
                &run_ssh,
                "-c",
                &run_signing_key,
            ],
        );
    }
    args.push(match signer {
        Signer::RunKey { .. } => "-S",
        Signer::Unsigned => "--no-gpg-sign",
        Signer::Git => "-S",
        Signer::Eval { key: Some(_) } => "-S",
        Signer::Eval { key: None } => "--no-gpg-sign",
    });
    if matches!(signer, Signer::Git) {
        crate::program::signing_programs(repo)?;
    }
    let fallback = if fallback {
        format!("{FALLBACK_TRAILER}\n")
    } else {
        String::new()
    };
    let message =
        format!("{message}\n\nAdlc-Actor: {actor}\n{source}Adlc-Signer: {mode}\n{fallback}");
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
                Signer::Git => Error::new(error.message, GIT_SIGNING_NEXT),
                Signer::Eval { .. } => Error::new(error.message, "Use an unencrypted SSH eval key outside the repository, then restart the eval process."),
                Signer::RunKey { .. } => Error::new(error.message, "Start a new run; its core makes a new signer key."),
            }
        }
    })
}

/// Fail at process startup rather than waiting for an SSH passphrase later.
pub fn validate_eval_key(repo: &Path, key: &Path) -> Result<(), Error> {
    eval_public_key(repo, key).map(|_| ())
}

/// SSH options stay separate from the absolute, regular-file operand.
pub fn eval_public_key(repo: &Path, key: &Path) -> Result<String, Error> {
    eval_key_path(key)?;
    let program = signing_ssh_keygen(repo)?;
    let out = std::process::Command::new(program.executable)
        .args(["-y", "-P", "", "-f"])
        .arg(ssh_path(key))
        .arg("--")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| {
            Error::new(
                "Cannot check the eval SSH key.",
                "Install ssh-keygen outside the repository and restart the eval process.",
            )
        })?;
    if !out.status.success() {
        return Err(Error::new(
            "The eval SSH key is unreadable or encrypted.",
            "Use an SSH private key with no passphrase in the dedicated eval folder.",
        ));
    }
    let text = String::from_utf8(out.stdout).map_err(|_| {
        Error::new(
            "Invalid SSH public key output.",
            "Generate an unencrypted SSH eval key and retry.",
        )
    })?;
    let fields: Vec<_> = text.split_whitespace().take(2).collect();
    if fields.len() != 2 {
        return Err(Error::new(
            "Invalid SSH public key output.",
            "Generate an unencrypted SSH eval key and retry.",
        ));
    }
    // A private key's comment is data, never another allowed-signers entry.
    Ok(fields.join(" "))
}

fn eval_key_path(key: &Path) -> Result<(), Error> {
    if !key.is_absolute()
        || key.as_os_str().to_string_lossy().starts_with('-')
        || !std::fs::symlink_metadata(key).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
    {
        return Err(Error::new(
            "Invalid eval key path.",
            "Use an absolute path to a regular SSH private key, not a symlink or option.",
        ));
    }
    Ok(())
}

/// Reads only commit headers: a trailer or statement field is not a signature.
pub fn has_signature(repo: &Path, commit: &str) -> Result<bool, Error> {
    let raw = git::commit(repo, commit)?;
    Ok(raw
        .split(|b| *b == b'\n')
        .take_while(|line| !line.is_empty())
        .any(|line| line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 ")))
}

/// Local approval checks only signature shape. Only the host verifies identity.
pub fn signature_shaped(repo: &Path, commit: &str) -> Result<bool, Error> {
    let raw = git::commit(repo, commit)?;
    let format = object_format(repo)?;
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
    Ok(explicit_actor(repo, commit)?.unwrap_or("run").into())
}

/// A single known actor trailer, without the fallback for legacy statements.
pub fn explicit_actor(repo: &Path, commit: &str) -> Result<Option<&'static str>, Error> {
    let message = match crate::memo::message(repo, commit) {
        Some(Ok(Some(message))) => message,
        Some(Err(error)) => return Err(error),
        _ => git::uncached(repo, &["show", "-s", "--format=%B", commit], &[])?,
    };
    let text = String::from_utf8_lossy(&message);
    let values: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("Adlc-Actor: "))
        .collect();
    Ok(match values.as_slice() {
        ["run"] => Some("run"),
        ["person"] => Some("person"),
        ["eval"] => Some("eval"),
        ["express"] => Some("express"),
        ["policy"] => Some("policy"),
        ["leader"] => Some("leader"),
        _ => None,
    })
}

/// The approver of a `policy` statement: exactly one known `Adlc-Approver` trailer.
/// Other actors, unknown values and repeated trailers have none.
pub fn approver(repo: &Path, commit: &str) -> Result<Option<Approver>, Error> {
    if actor(repo, commit)? != "policy" {
        return Ok(None);
    }
    let message = git::run(repo, &["show", "-s", "--format=%B", commit], &[])?;
    let text = String::from_utf8_lossy(&message);
    let values: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("Adlc-Approver: "))
        .collect();
    Ok(match values.as_slice() {
        [value] => Approver::parse(value),
        _ => None,
    })
}

/// The approval source of a person statement. A person statement without the
/// trailer is from the terminal, the only source before chat approval. Other
/// actors, unknown values and repeated trailers have no source.
pub fn approval_source(repo: &Path, commit: &str) -> Result<Option<ApprovalSource>, Error> {
    if actor(repo, commit)? != "person" {
        return Ok(None);
    }
    let message = git::run(repo, &["show", "-s", "--format=%B", commit], &[])?;
    let text = String::from_utf8_lossy(&message);
    let values: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("Adlc-Approval-Source: "))
        .collect();
    Ok(match values.as_slice() {
        [] | ["terminal"] => Some(ApprovalSource::Terminal),
        ["chat"] => Some(ApprovalSource::Chat),
        ["remote"] => Some(ApprovalSource::Remote),
        ["prompt"] => Some(ApprovalSource::Prompt),
        _ => None,
    })
}

impl ApprovalSource {
    /// Reads the value of an `Adlc-Approval-Source` trailer.
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Terminal, Self::Chat, Self::Remote, Self::Prompt]
            .into_iter()
            .find(|source| source.as_str() == text)
    }
}

pub(crate) fn verify(repo: &Path, commit: &str, verify: &Verify) -> Result<(), Error> {
    if let Verify::AllowedSigners(file) = verify {
        let config = format!("gpg.ssh.allowedSignersFile={}", config_path(file));
        let raw = git::commit(repo, commit)?;
        let format = object_format(repo)?;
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
        let mut command = crate::git_read_command(repo)?;
        #[cfg(unix)]
        let program = crate::program::trusted_program("ssh-keygen", repo)?;
        #[cfg(not(unix))]
        let program = crate::program::bundled_ssh_keygen(repo, Path::new(command.get_program()))
            .map_or_else(|| crate::program::trusted_program("ssh-keygen", repo), Ok)?;
        #[cfg(not(unix))]
        windows_verifier_environment(&mut command, &program.executable)?;
        // scratch: allow: production code; Git's own temporary folder.
        let temp = std::env::temp_dir();
        let output = command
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
            return Err(verification_error(commit, &program.executable, &output));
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

/// The object format of `repo`, read once per request.
fn object_format(repo: &Path) -> Result<String, Error> {
    match crate::memo::object_format(repo) {
        Some(format) => Ok(format.to_string()),
        // Git names a format that this tool does not know, or none: say what git says.
        None => git::text(repo, &["rev-parse", "--show-object-format"], &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_verifier_paths_drop_verbatim_prefixes() {
        for (path, expected) in [
            (
                r"\\?\C:\Program Files\Git\usr\bin\ssh-keygen.exe",
                "C:/Program Files/Git/usr/bin/ssh-keygen.exe",
            ),
            (
                r"\\?\UNC\server\share\Git\usr\bin",
                "//server/share/Git/usr/bin",
            ),
            (
                r"C:\Program Files\Git\usr\bin",
                "C:/Program Files/Git/usr/bin",
            ),
        ] {
            assert_eq!(windows_path(Path::new(path)), expected);
        }
    }

    #[test]
    fn windows_verifier_environment_keeps_a_trusted_path_and_home_only() {
        // scratch: allow: only paths in an environment; nothing is created.
        let temp = std::env::temp_dir();
        let existing = temp.join("trusted tools");
        let program = temp.join("Git installation/usr/bin/ssh-keygen.exe");
        let mut command = adlc_conformance::test_env::git();
        command.env_clear().env("PATH", &existing);
        windows_verifier_environment(&mut command, &program).unwrap();
        let env: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        let paths: Vec<_> =
            std::env::split_paths(env[std::ffi::OsStr::new("PATH")].unwrap()).collect();
        assert_eq!(
            paths,
            [
                std::path::PathBuf::from(windows_path(program.parent().unwrap())),
                existing
            ]
        );
        for key in ["HOME", "USERPROFILE"] {
            assert_eq!(
                env.get(std::ffi::OsStr::new(key)).copied().flatten(),
                std::env::var_os(key).as_deref()
            );
        }
        assert!(env.keys().all(|key| {
            ["PATH", "HOME", "USERPROFILE"]
                .iter()
                .any(|allowed| key == allowed)
        }));
    }

    #[test]
    fn verification_errors_include_status_and_both_scrubbed_streams() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        let token = ["gh", "p_", &"x".repeat(36)].concat();
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(if cfg!(unix) { 7 << 8 } else { 7 }),
            stdout: format!("verifier stdout {token}").into_bytes(),
            stderr: b"verifier stderr".to_vec(),
        };
        let error = verification_error("synthetic-commit", Path::new("ssh-keygen"), &output);
        assert!(error.message.contains("exit code 7"), "{error}");
        assert!(
            error.message.contains("stdout: verifier stdout [redacted]"),
            "{error}"
        );
        assert!(error.message.contains("stderr: verifier stderr"), "{error}");
        assert!(error.message.contains("ssh-keygen"), "{error}");
        assert!(!error.message.contains(&token), "{error}");
    }
}
