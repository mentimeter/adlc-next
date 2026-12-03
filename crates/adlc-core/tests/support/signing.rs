//! Throwaway SSH signing for tests run by the isolated-child helper.
use std::{path::Path, process::Command};

pub fn ssh(repo: &Path) -> bool {
    assert!(
        std::env::var_os("ADLC_SIGNING_TEST").is_some(),
        "Run signing tests through the isolated-child helper."
    );
    let key = repo.join(".git/synthetic-signing-key");
    let Some(output) = adlc_conformance::test_env::ssh_keygen(
        "this signed approval test",
        Command::new("ssh-keygen")
            .args(["-t", "ed25519", "-N", "", "-C", "a@example.org", "-q", "-f"])
            .arg(&key),
    ) else {
        return false;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let allowed = repo.join(".git/synthetic-allowed-signers");
    std::fs::write(&allowed, format!("a@example.org {public}")).unwrap();
    for (name, value) in [
        ("user.email", "a@example.org".into()),
        ("gpg.format", "ssh".into()),
        ("user.signingkey", key.to_string_lossy().replace('\\', "/")),
        (
            "gpg.ssh.allowedSignersFile",
            allowed.to_string_lossy().replace('\\', "/"),
        ),
    ] {
        let output = adlc_conformance::test_env::git()
            .current_dir(repo)
            .args(["config", name, &value])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    true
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
