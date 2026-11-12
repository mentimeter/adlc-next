mod support;
use adlc_evidence::*;
use std::process::Command;
use support::*;

#[test]
fn git_ssh_signs_verifies_and_marks_actor() {
    let repo = Repo::new();
    let Some((_, verify)) = key(&repo.0) else {
        return;
    };
    let commit = append(&repo.0, TICKET, statement(&repo.0, "build"), &Signer::Git).unwrap();
    assert!(has_signature(&repo.0, &commit).unwrap());
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
    assert!(git(&repo.0, &["show", "-s", "--format=%B", &commit]).contains("Adlc-Actor: run"));
}

#[cfg(unix)]
#[test]
fn git_gpg_signs_verifies_without_overriding_user_config() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    let home = repo.0.join("gpg");
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new("gpg");
    command
        .env("HOME", &repo.0)
        .env("GNUPGHOME", &home)
        .env("GIT_CONFIG_GLOBAL", repo.0.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "--batch",
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-gen-key",
            "Synthetic <a@example.org>",
            "ed25519",
            "sign",
            "0",
        ]);
    let output = match command.output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("Skipping GPG signing: install gpg.");
            return;
        }
        result => result.expect("Install gpg to run signing tests in CI."),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let wrapper = repo.0.join("isolated-gpg");
    std::fs::write(&wrapper, format!("#!/bin/sh\nexport HOME='{}'\nexport GNUPGHOME='{}'\nexport GIT_CONFIG_GLOBAL='{}'\nexport GIT_CONFIG_NOSYSTEM=1\nexec gpg \"$@\"\n", repo.0.display(), home.display(), repo.0.join("no-global").display())).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (k, v) in [
        ("gpg.format", "openpgp"),
        ("user.signingkey", "a@example.org"),
        ("gpg.program", wrapper.to_str().unwrap()),
    ] {
        git(&repo.0, &["config", k, v]);
    }
    let commit = append(&repo.0, TICKET, statement(&repo.0, "build"), &Signer::Git).unwrap();
    assert!(has_signature(&repo.0, &commit).unwrap());
    git(&repo.0, &["verify-commit", &commit]);
    assert!(git(&repo.0, &["show", "-s", "--format=%B", &commit]).contains("Adlc-Actor: run"));
    let _ = Command::new("gpgconf")
        .env("HOME", &repo.0)
        .env("GNUPGHOME", &home)
        .args(["--kill", "gpg-agent"])
        .output();
}

#[test]
fn unsigned_chain_never_calls_host() {
    struct PanicHost;
    impl HostVerifier for PanicHost {
        fn verify(&self, _: &str) -> Result<HostVerification, Error> {
            panic!("unsigned chains must not call the API")
        }
    }
    let repo = Repo::new();
    chain(&repo.0, &Signer::Unsigned);
    let report = check_chain(
        &repo.0,
        TICKET,
        &Verify::Host(&PanicHost, &Domain::parse("example.org").unwrap()),
    )
    .unwrap();
    assert_eq!(report.signatures.summary, "unsigned");
    assert_eq!(report.signatures.commits.len(), 3);
}
