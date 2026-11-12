//! Throwaway SSH signing for tests run by the isolated-child helper.
use std::{path::Path, process::Command};

pub fn ssh(repo: &Path) -> bool {
    assert!(
        std::env::var_os("ADLC_SIGNING_TEST").is_some(),
        "Run signing tests through the isolated-child helper."
    );
    let key = repo.join("synthetic-signing-key");
    let output = match Command::new("ssh-keygen")
        .args(["-t", "ed25519", "-N", "", "-C", "a@example.org", "-q", "-f"])
        .arg(&key)
        .output()
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("Skipping signed approval: install ssh-keygen.");
            return false;
        }
        result => result.expect("Install ssh-keygen to run signed approval tests in CI."),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let allowed = repo.join("synthetic-allowed-signers");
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
        let output = Command::new("git")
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
pub fn signal_repo(repo: &Path) {
    use std::io::Write;
    assert!(
        ssh(repo),
        "Install ssh-keygen to run signal signing scenarios."
    );
    let mut exclude = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(repo.join(".git/info/exclude"))
        .unwrap();
    writeln!(
        exclude,
        "\n/synthetic-signing-key\n/synthetic-signing-key.pub\n/synthetic-allowed-signers"
    )
    .unwrap();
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
