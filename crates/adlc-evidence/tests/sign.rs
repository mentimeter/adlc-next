mod support;
use adlc_evidence::*;
use std::process::Command;
use support::*;

#[test]
fn git_ssh_signs_verifies_and_marks_actor() {
    if isolated("git_ssh_signs_verifies_and_marks_actor") {
        return;
    }
    let repo = Repo::new();
    let Some((_, verify)) = key(&repo.0) else {
        return;
    };
    let commit = append(&repo.0, TICKET, statement(&repo.0, "build"), &Signer::Git).unwrap();
    assert!(has_signature(&repo.0, &commit).unwrap());
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
    assert!(git(&repo.0, &["show", "-s", "--format=%B", &commit]).contains("Adlc-Actor: run"));
}

#[test]
#[cfg_attr(windows, ignore = "GPG signing on Windows is tracked in #67")]
fn git_gpg_signs_verifies_without_overriding_user_config() {
    if isolated("git_gpg_signs_verifies_without_overriding_user_config") {
        return;
    }
    let repo = Repo::new();
    let home = std::env::var_os("GNUPGHOME").expect("isolated keyring");
    assert!(std::path::Path::new(&home).is_absolute());
    assert!(std::path::Path::new(&home).is_dir());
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
    let output = match run_command(&mut command, &[], COMMAND_TIMEOUT) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("Skipping GPG signing: install gpg.");
            return;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            panic!("Install gpg to run signing tests in CI: {error}");
        }
        Err(error) => panic!("{error}"),
        Ok(output) => output,
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for (k, v) in [
        ("gpg.format", "openpgp"),
        ("user.email", "a@example.org"),
        ("user.signingkey", "a@example.org"),
        ("gpg.program", "gpg"),
    ] {
        git(&repo.0, &["config", k, v]);
    }
    let commit = append(&repo.0, TICKET, statement(&repo.0, "build"), &Signer::Git).unwrap();
    assert!(has_signature(&repo.0, &commit).unwrap());
    git(&repo.0, &["verify-commit", &commit]);
    assert!(git(&repo.0, &["show", "-s", "--format=%B", &commit]).contains("Adlc-Actor: run"));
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

#[test]
fn signed_chain_reports_host_identity_and_rejects_run_approval() {
    if isolated("signed_chain_reports_host_identity_and_rejects_run_approval") {
        return;
    }
    struct Host {
        email: &'static str,
    }
    impl HostVerifier for Host {
        fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
            Ok(HostVerification {
                sha: sha.into(),
                verified: true,
                reason: "valid".into(),
                committer_email: self.email.into(),
            })
        }
    }
    let repo = Repo::new();
    if key(&repo.0).is_none() {
        return;
    }
    let domain = Domain::parse("example.org").unwrap();
    let host = Host {
        email: "a@example.org",
    };
    let remote = repo.bare();
    let root = append_person(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Git,
    )
    .unwrap();
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        root
    );
    let report = check_chain(&repo.0, TICKET, &Verify::Host(&host, &domain)).unwrap();
    assert_eq!(report.signatures.summary, "certified");
    let outside = Host {
        email: "a@outside.example.org",
    };
    assert_eq!(
        check_chain(&repo.0, TICKET, &Verify::Host(&outside, &domain))
            .unwrap()
            .signatures
            .summary,
        "evidence-only"
    );
    let run = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Git,
    )
    .unwrap();
    let report = check_chain(&repo.0, TICKET, &Verify::Host(&host, &domain)).unwrap();
    assert_eq!(report.signatures.summary, "evidence-only");
    assert_eq!(
        report.signatures.commits[1].outcome,
        Outcome::EvidenceOnly {
            reason: "approval-by-run".into()
        }
    );
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        run
    );
}

#[test]
fn host_cannot_certify_a_different_sha() {
    if isolated("host_cannot_certify_a_different_sha") {
        return;
    }
    struct WrongSha;
    impl HostVerifier for WrongSha {
        fn verify(&self, _: &str) -> Result<HostVerification, Error> {
            Ok(HostVerification {
                sha: "b".repeat(40),
                verified: true,
                reason: "valid".into(),
                committer_email: "a@example.org".into(),
            })
        }
    }
    let repo = Repo::new();
    if key(&repo.0).is_none() {
        return;
    }
    append(&repo.0, TICKET, statement(&repo.0, "build"), &Signer::Git).unwrap();
    assert!(
        check_chain(
            &repo.0,
            TICKET,
            &Verify::Host(&WrongSha, &Domain::parse("example.org").unwrap())
        )
        .is_err()
    );
}
