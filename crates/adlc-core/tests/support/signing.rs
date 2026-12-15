//! Throwaway SSH signing for tests run by the isolated-child helper.
#[cfg(unix)]
use std::path::PathBuf;
use std::{path::Path, process::Command};

/// The email of the synthetic signer.
const SIGNER: &str = "a@example.org";

pub fn ssh(repo: &Path) -> bool {
    assert!(
        std::env::var_os("ADLC_SIGNING_TEST").is_some(),
        "Run signing tests through the isolated-child helper."
    );
    let key = repo.join(".git/synthetic-signing-key");
    if !key_pair(&key) {
        return false;
    }
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let allowed = repo.join(".git/synthetic-allowed-signers");
    std::fs::write(&allowed, format!("{SIGNER} {public}")).unwrap();
    write_signing_config(
        repo,
        &[
            ("user", "email", SIGNER.into()),
            ("gpg", "format", "ssh".into()),
            (
                "user",
                "signingkey",
                key.to_string_lossy().replace('\\', "/"),
            ),
            (
                "gpg \"ssh\"",
                "allowedSignersFile",
                allowed.to_string_lossy().replace('\\', "/"),
            ),
        ],
    );
    true
}

/// Puts a throwaway key pair at `key` and `key.pub`. `false` means that ssh-keygen is missing and the
/// test skips.
///
/// On Unix, the test binary makes one key pair, and each repository gets its own copy. A copy keeps
/// the owner-only mode that ssh-keygen needs. Other systems make a key pair for each repository, so
/// the key file keeps the access rules that ssh-keygen gave it.
fn key_pair(key: &Path) -> bool {
    #[cfg(unix)]
    {
        let Some(shared) = shared_key_pair() else {
            return false;
        };
        std::fs::copy(shared, key).unwrap();
        std::fs::copy(shared.with_extension("pub"), key.with_extension("pub")).unwrap();
        true
    }
    #[cfg(not(unix))]
    {
        generate(key)
    }
}

/// Runs ssh-keygen to make a new key pair at `key`.
fn generate(key: &Path) -> bool {
    let Some(output) = adlc_conformance::test_env::ssh_keygen(
        "this signed approval test",
        Command::new("ssh-keygen")
            .args(["-t", "ed25519", "-N", "", "-C", SIGNER, "-q", "-f"])
            .arg(key),
    ) else {
        return false;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

/// The private key of this test binary's key pair, made at run time on first use.
///
/// The pair lives in a folder under Cargo's temporary target folder, named after this test binary and
/// its build time, so a rebuilt binary makes a new pair. Each process that finds no folder makes the
/// pair in a private folder and renames it into place, so no reader sees half a pair.
#[cfg(unix)]
fn shared_key_pair() -> Option<&'static Path> {
    static KEY: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let exe = std::env::current_exe().unwrap();
        let built = std::fs::metadata(&exe)
            .and_then(|meta| meta.modified())
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = exe.file_stem().unwrap().to_string_lossy();
        // scratch: allow; one small folder for each test binary build, reused by its test processes.
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let folder = root.join(format!("synthetic-signing-{name}-{built}"));
        let key = folder.join("key");
        if key.with_extension("pub").exists() {
            return Some(key);
        }
        std::fs::create_dir_all(&root).unwrap();
        // scratch: allow; renamed into place or removed below.
        let staged = root.join(format!(
            "synthetic-signing-{name}-{built}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&staged);
        std::fs::create_dir(&staged).unwrap();
        if !generate(&staged.join("key")) {
            let _ = std::fs::remove_dir_all(&staged);
            return None;
        }
        if std::fs::rename(&staged, &folder).is_err() {
            // Another process made the pair first.
            std::fs::remove_dir_all(&staged).unwrap();
        }
        assert!(
            key.with_extension("pub").exists(),
            "The shared signing key is missing at {}. Remove the folder and run the tests again.",
            folder.display()
        );
        Some(key)
    })
    .as_deref()
}

/// Writes `entries` (section, key, value) into the repository config of `repo` in one write,
/// without a git process for each key. An earlier `user.email` is replaced, as `git config` would.
fn write_signing_config(repo: &Path, entries: &[(&str, &str, String)]) {
    let path = repo.join(".git/config");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut kept = String::new();
    let mut section = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            section = trimmed
                .trim_start_matches('[')
                .trim_end_matches(']')
                .trim()
                .to_ascii_lowercase();
        } else if section == "user"
            && trimmed
                .split('=')
                .next()
                .is_some_and(|key| key.trim().eq_ignore_ascii_case("email"))
        {
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    for (section, key, value) in entries {
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        kept.push_str(&format!("[{section}]\n\t{key} = \"{value}\"\n"));
    }
    std::fs::write(&path, kept).unwrap();
}

/// Keep generated signing material out of signal and pack diffs.
///
/// Without ssh-keygen, [`ssh`] prints why the test skips. The setup cannot return from the test, so the
/// isolated child that runs it ends as skipped, and the parent test reads that.
pub fn signal_repo(repo: &Path) {
    if !ssh(repo) {
        adlc_conformance::test_env::end_skipped_child();
    }
}

/// Exercise the person's approval entry point, never the agent answer verb.
pub fn approve_signal_plan(repo: &Path, run: &str) {
    struct Yes;
    impl adlc_core::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    let repo = adlc_core::git::discover(repo).unwrap();
    let result = adlc_core::approve::approve(&repo, run, &mut Yes);
    assert!(result.is_ok(), "{result:?}");
}
