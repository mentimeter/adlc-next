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
