use crate::support;
use adlc_evidence::*;
use std::process::Command;
use support::*;

#[cfg(unix)]
#[test]
fn person_approval_rejects_x509_before_updating_or_pushing_ref() {
    if isolated("sign::person_approval_rejects_x509_before_updating_or_pushing_ref") {
        return;
    }
    for existing in [false, true] {
        let repo = Repo::new();
        let remote = repo.bare();
        if existing {
            append(
                &repo.0,
                TICKET,
                statement(&repo.0, "build"),
                &Signer::Unsigned,
            )
            .unwrap();
        }
        let before = read_chain(&repo.0, TICKET).unwrap();
        let published = read_chain(&remote, TICKET).unwrap();
        let program = repo.0.join("fake-signer");
        let marker = repo.0.join("signer-called");
        let armor = format!("-----{} SIGNED {}-----", "BEGIN", "MESSAGE");
        write_executable(
            &program,
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf called > '{}'\nprintf '%s\\n' '{armor}'\nprintf '[GNUPG:] SIG_CREATED D 1 8 00 0 synthetic\\n' >&2\n",
                marker.display()
            ),
            0o700,
        );
        git(&repo.0, &["config", "gpg.format", "x509"]);
        // Signed writes refuse a clone-local signing program path, so the person's global
        // config names the fake signer.
        let global = std::env::var_os("GIT_CONFIG_GLOBAL").expect("isolated global config");
        git(
            &repo.0,
            &[
                "config",
                "--file",
                global.to_str().unwrap(),
                "gpg.x509.program",
                program.to_str().unwrap(),
            ],
        );
        git(&repo.0, &["config", "user.signingkey", "synthetic"]);
        let result = append_person(
            &repo.0,
            TICKET,
            statement(&repo.0, "plan-approval"),
            &Signer::Git,
        );
        assert!(marker.is_file(), "the fake signer must run");
        assert_eq!(
            read_chain(&repo.0, TICKET).unwrap(),
            before,
            "no local ref update"
        );
        assert_eq!(read_chain(&remote, TICKET).unwrap(), published, "no push");
        let error = result.unwrap_err();
        assert_eq!(
            error.next,
            "Use an OpenPGP or SSH signing key (gpg.format openpgp or ssh), then run approve again."
        );
    }
}

#[test]
fn person_signature_shape_rejects_duplicate_headers() {
    // Git indents every line returned by a signer, so a fake signer cannot
    // produce a second top-level header. Check the shared pre-publication parser.
    let armor = format!("-----{} PGP {}-----", "BEGIN", "SIGNATURE");
    for second in ["gpgsig", "gpgsig-sha256"] {
        let raw = format!("gpgsig {armor}\n{second} {armor}\n\nmessage\n");
        assert!(!signature_header(raw.as_bytes(), b"gpgsig"));
    }
}

#[test]
fn git_ssh_signs_verifies_and_marks_actor() {
    if isolated("sign::git_ssh_signs_verifies_and_marks_actor") {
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

#[cfg(windows)]
#[test]
fn windows_signature_verification_ignores_clone_program_and_revocations() {
    if isolated("sign::windows_signature_verification_ignores_clone_program_and_revocations") {
        return;
    }
    let repo = Repo::new();
    let Some((signer, verify)) = key(&repo.0) else {
        return;
    };
    append(&repo.0, TICKET, statement(&repo.0, "build"), &signer).unwrap();
    let program = repo.0.join("clone-verifier-must-not-run.exe");
    git(
        &repo.0,
        &["config", "gpg.ssh.program", program.to_str().unwrap()],
    );
    let revoked = repo.0.join("revoked signers");
    std::fs::write(
        &revoked,
        std::fs::read(repo.0.join("test signing key.pub")).unwrap(),
    )
    .unwrap();
    git(
        &repo.0,
        &[
            "config",
            "gpg.ssh.revocationFile",
            revoked.to_str().unwrap(),
        ],
    );
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
}

#[test]
fn git_gpg_signs_verifies_without_overriding_user_config() {
    if isolated("sign::git_gpg_signs_verifies_without_overriding_user_config") {
        return;
    }
    let repo = Repo::new();
    let home = std::env::var_os("GNUPGHOME").expect("isolated keyring");
    let folder = std::env::var_os(KEYRING_FOLDER).expect("isolated keyring folder");
    assert!(std::path::Path::new(&folder).is_absolute());
    assert!(std::path::Path::new(&folder).is_dir());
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
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip("GPG signing", "the program `gpg`", "Install gpg.");
            return;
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
fn failed_git_signing_writes_the_rest_of_the_run_unsigned() {
    if isolated("sign::failed_git_signing_writes_the_rest_of_the_run_unsigned") {
        return;
    }
    struct PanicHost;
    impl HostVerifier for PanicHost {
        fn verify(&self, _: &str) -> Result<HostVerification, Error> {
            panic!("unsigned statements must not call the API")
        }
    }
    // Each row is a signing setup that cannot sign on this machine.
    let rows: [&[(&str, &str)]; 2] = [
        &[
            ("gpg.format", "openpgp"),
            ("user.signingkey", "missing@example.org"),
        ],
        &[
            ("gpg.format", "ssh"),
            ("user.signingkey", "/missing/synthetic-key.pub"),
        ],
    ];
    for row in rows {
        let repo = Repo::new();
        for (key, value) in row {
            git(&repo.0, &["config", key, value]);
        }
        let config = std::fs::read(repo.0.join(".git/config")).unwrap();
        take_signing_fallback();
        let approval = append_express(
            &repo.0,
            TICKET,
            statement(&repo.0, "plan-approval"),
            &Signer::Git,
        )
        .unwrap_or_else(|error| panic!("{row:?}: the approval falls back: {error}"));
        assert!(take_signing_fallback(), "{row:?}: the failure is reported");
        let message = git(&repo.0, &["show", "-s", "--format=%B", &approval]);
        assert!(
            message.contains("Adlc-Signer: unsigned"),
            "{row:?}: {message}"
        );
        assert!(signing_fell_back(&repo.0, &approval).unwrap(), "{row:?}");
        assert!(!has_signature(&repo.0, &approval).unwrap(), "{row:?}");
        for step in ["build", "certificate"] {
            let commit = append(&repo.0, TICKET, statement(&repo.0, step), &Signer::Git)
                .unwrap_or_else(|error| panic!("{row:?} {step}: {error}"));
            assert!(
                signing_fell_back(&repo.0, &commit).unwrap(),
                "{row:?} {step}"
            );
            assert!(
                !take_signing_fallback(),
                "{row:?} {step}: a later statement does not try git again"
            );
        }
        let report = check_chain_with_express(
            &repo.0,
            TICKET,
            &Verify::Host(&PanicHost, &Domain::parse("example.org").unwrap()),
            true,
        )
        .unwrap();
        assert_eq!(report.signatures.summary, "unsigned", "{row:?}");
        assert_eq!(
            std::fs::read(repo.0.join(".git/config")).unwrap(),
            config,
            "{row:?}: the core changes no git config"
        );
    }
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
    if isolated("sign::signed_chain_reports_host_identity_and_rejects_run_approval") {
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
    if isolated("sign::host_cannot_certify_a_different_sha") {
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

#[test]
fn person_approval_records_its_source_before_the_signer_trailer() {
    let repo = Repo::new();
    let run = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    assert_eq!(approval_source(&repo.0, &run).unwrap(), None);
    let chat = append_person_from(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Unsigned,
        ApprovalSource::Chat,
    )
    .unwrap();
    assert!(
        git(&repo.0, &["show", "-s", "--format=%B", &chat])
            .ends_with("Adlc-Actor: person\nAdlc-Approval-Source: chat\nAdlc-Signer: unsigned")
    );
    assert_eq!(actor(&repo.0, &chat).unwrap(), "person");
    assert_eq!(
        approval_source(&repo.0, &chat).unwrap(),
        Some(ApprovalSource::Chat)
    );
}

#[test]
fn approval_source_reads_a_missing_trailer_as_terminal() {
    let repo = Repo::new();
    let tree = git(&repo.0, &["hash-object", "-t", "tree", "-w", "/dev/null"]);
    let commit = |message: &str| git(&repo.0, &["commit-tree", &tree, "-m", message]);
    let source = |message: &str| approval_source(&repo.0, &commit(message)).unwrap();
    assert_eq!(
        source("Record plan-approval\n\nAdlc-Actor: person\nAdlc-Signer: unsigned"),
        Some(ApprovalSource::Terminal)
    );
    assert_eq!(
        source(
            "Record plan-approval\n\nAdlc-Actor: person\nAdlc-Approval-Source: terminal\nAdlc-Signer: unsigned"
        ),
        Some(ApprovalSource::Terminal)
    );
    for unknown in ["harness", "chat\nAdlc-Approval-Source: chat"] {
        assert_eq!(
            source(&format!(
                "Record plan-approval\n\nAdlc-Actor: person\nAdlc-Approval-Source: {unknown}\nAdlc-Signer: unsigned"
            )),
            None
        );
    }
    assert_eq!(
        source(
            "Record build\n\nAdlc-Actor: run\nAdlc-Approval-Source: chat\nAdlc-Signer: unsigned"
        ),
        None
    );
}
