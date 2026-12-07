use crate::support;
use adlc_evidence::*;
use support::*;

#[test]
fn eval_statements_carry_eval_true() {
    let repo = Repo::new();
    for step in ["plan-approval", "build", "certificate"] {
        append(
            &repo.0,
            TICKET,
            statement(&repo.0, step),
            &Signer::Eval { key: None },
        )
        .unwrap();
    }
    let report = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    assert!(report.eval);
    assert_eq!(report.signatures.summary, "eval");
    for (sha, bytes) in read_chain(&repo.0, TICKET).unwrap() {
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"eval\":true"), "{text}");
        assert_eq!(actor(&repo.0, &sha).unwrap(), "eval");
        assert!(git(&repo.0, &["show", "-s", "--format=%B", &sha]).contains("Adlc-Signer: eval"));
    }
}
#[test]
fn eval_false_is_not_canonical() {
    let repo = Repo::new();
    let text = String::from_utf8(bytes(&statement(&repo.0, "build")))
        .unwrap()
        .replacen(
            "\"step\":\"build\",",
            "\"step\":\"build\",\"eval\":false,",
            1,
        );
    let error = check_statements(TICKET, &[text.into_bytes()], None).unwrap_err();
    assert!(error.message.contains("not-canonical"), "{error}");
}
#[test]
fn mixed_eval_chain_is_refused() {
    let repo = Repo::new();
    let real = statement(&repo.0, "build");
    let mut eval = statement(&repo.0, "review");
    eval.predicate.eval = true;
    eval.predicate.previous = Some(sha256(&bytes(&real)));
    let error = check_statements(TICKET, &[bytes(&real), bytes(&eval)], None).unwrap_err();
    assert!(error.message.contains("mixed-eval-chain"), "{error}");
}
#[test]
fn person_cannot_append_to_an_eval_chain() {
    let repo = Repo::new();
    append(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Eval { key: None },
    )
    .unwrap();
    let before = read_chain(&repo.0, TICKET).unwrap();
    assert!(
        append_person(
            &repo.0,
            TICKET,
            statement(&repo.0, "plan-approval"),
            &Signer::Unsigned
        )
        .is_err()
    );
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), before);
    let other = Repo::new();
    append(
        &other.0,
        TICKET,
        statement(&other.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    assert!(
        append(
            &other.0,
            TICKET,
            statement(&other.0, "review"),
            &Signer::Eval { key: None }
        )
        .is_err()
    );
}
#[test]
fn eval_key_signs_with_the_eval_identity() {
    let repo = Repo::new();
    let key = repo.0.join("generated-eval-key");
    let Some(out) = adlc_conformance::test_env::ssh_keygen(
        "eval_key_signs_with_the_eval_identity",
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key),
    ) else {
        return;
    };
    assert!(out.status.success());
    let sha = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Eval { key: Some(key) },
    )
    .unwrap();
    assert!(has_signature(&repo.0, &sha).unwrap());
    assert_eq!(
        git(&repo.0, &["show", "-s", "--format=%cn <%ce>", &sha]),
        "adlc-next eval <eval@adlc-next.invalid>"
    );
    let allowed = repo.0.join("allowed");
    let public = std::fs::read_to_string(repo.0.join("generated-eval-key.pub")).unwrap();
    std::fs::write(&allowed, format!("eval@adlc-next.invalid {public}")).unwrap();
    assert!(
        check_chain(&repo.0, TICKET, &Verify::AllowedSigners(allowed))
            .unwrap()
            .eval
    );
}

#[test]
fn eval_key_operands_are_validated_and_never_shell_code() {
    let repo = Repo::new();
    for invalid in [
        std::path::Path::new("-option"),
        std::path::Path::new("Cargo.toml"),
        repo.0.as_path(),
    ] {
        let error = eval_public_key(&repo.0, invalid).unwrap_err();
        assert!(error.message.contains("Invalid eval key path"), "{error}");
    }
    let key = repo.0.join("eval; key");
    let Some(out) = adlc_conformance::test_env::ssh_keygen(
        "eval_key_operands_are_validated_and_never_shell_code (with a real key)",
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key),
    ) else {
        return;
    };
    assert!(out.status.success());
    let public = eval_public_key(&repo.0, &key).unwrap();
    assert!(public.starts_with("ssh-ed25519 "));
    #[cfg(unix)]
    {
        let link = repo.0.join("key-link");
        std::os::unix::fs::symlink(&key, &link).unwrap();
        assert!(
            eval_public_key(&repo.0, &link)
                .unwrap_err()
                .message
                .contains("Invalid eval key path")
        );
    }
}
