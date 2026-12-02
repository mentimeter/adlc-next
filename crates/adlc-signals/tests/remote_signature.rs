//! Signatures of remote decisions (contract §7.2, "Remote decisions"). The keys are made
//! at run time in a temporary folder; no key material is committed.
use adlc_signals::remote::{Action, Decision, Expected, Refused, check};
use std::path::{Path, PathBuf};

const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

fn scratch(name: &str) -> adlc_conformance::fixture::Scratch {
    let dir = adlc_conformance::target_scratch!(&format!("remote-signature-{name}"));
    // The trusted ssh-keygen lookup starts in a clone.
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir.path)
        .status()
        .unwrap();
    assert!(made.success());
    dir
}

/// A key made at run time in `dir` and its public key line. `None` without ssh-keygen
/// outside CI.
fn key(dir: &Path, name: &str) -> Option<(PathBuf, String)> {
    let key = dir.join(name);
    let made = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
        .arg(&key)
        .status();
    match made {
        Ok(status) if status.success() => {}
        _ if std::env::var_os("CI").is_none() => return None,
        other => panic!("Install ssh-keygen to run the remote decision tests: {other:?}"),
    }
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    Some((key, public.trim().to_string()))
}

fn sign(dir: &Path, key: &Path, namespace: &str, bytes: &[u8]) -> Vec<u8> {
    let file = dir.join("decision.json");
    std::fs::write(&file, bytes).unwrap();
    let _ = std::fs::remove_file(dir.join("decision.json.sig"));
    let signed = std::process::Command::new("ssh-keygen")
        .args(["-q", "-Y", "sign", "-n", namespace, "-f"])
        .arg(key)
        .arg(&file)
        .status()
        .unwrap();
    assert!(signed.success());
    std::fs::read(dir.join("decision.json.sig")).unwrap()
}

fn stop_decision() -> Vec<u8> {
    Decision::parse(
        format!(
            r#"{{"schema":"adlc.remote/1","repository":"acme/app","run":"{RUN}","action":"stop","question":"stop","nonce":"0123456789abcdef0123456789abcdef","issued":"2026-12-01T10:00:00Z","expires":"2026-12-02T10:00:00Z"}}"#
        )
        .as_bytes(),
    )
    .unwrap()
    .to_bytes()
}

fn expected() -> Expected<'static> {
    Expected {
        repository: Some("acme/app"),
        run: RUN,
        action: Action::Stop,
        question: None,
        plan: None,
        checks: None,
        commit: None,
        round: None,
        items: None,
        generation: None,
        answers: None,
        options: None,
        at: "2026-12-01T12:00:00Z",
    }
}

#[test]
fn a_listed_key_signs_a_decision_and_others_do_not() {
    let scratch = scratch("keys");
    let dir = scratch.path.clone();
    let Some((owner, owner_public)) = key(&dir, "owner") else {
        return;
    };
    let (agent, _) = key(&dir, "agent").unwrap();
    let decision = stop_decision();
    let keys = vec![owner_public];

    let signed = sign(&dir, &owner, adlc_evidence::REMOTE_NAMESPACE, &decision);
    assert!(check(&dir, &keys, &decision, &signed, &expected()).is_ok());

    // A key that the base does not list cannot sign for the owner.
    let forged = sign(&dir, &agent, adlc_evidence::REMOTE_NAMESPACE, &decision);
    let error = check(&dir, &keys, &decision, &forged, &expected()).unwrap_err();
    assert_eq!(error.0, Refused::Key, "{}", error.1);

    // A grant signature by the same key never counts as a decision.
    let grant = sign(&dir, &owner, adlc_evidence::GRANT_NAMESPACE, &decision);
    let error = check(&dir, &keys, &decision, &grant, &expected()).unwrap_err();
    assert_eq!(error.0, Refused::Key, "{}", error.1);

    // And a decision signature never counts as a grant.
    assert!(adlc_evidence::verify_grant_signature(&dir, &keys, &decision, &signed).is_err());

    // A changed byte voids the signature.
    let changed = String::from_utf8(decision.clone())
        .unwrap()
        .replace("\"nonce\":\"0", "\"nonce\":\"1")
        .into_bytes();
    assert_ne!(changed, decision);
    let error = check(&dir, &keys, &changed, &signed, &expected()).unwrap_err();
    assert_eq!(error.0, Refused::Key, "{}", error.1);
}

#[test]
fn a_signed_decision_for_another_run_is_refused() {
    let scratch = scratch("run");
    let dir = scratch.path.clone();
    let Some((owner, owner_public)) = key(&dir, "owner") else {
        return;
    };
    let decision = stop_decision();
    let signed = sign(&dir, &owner, adlc_evidence::REMOTE_NAMESPACE, &decision);
    let other = Expected {
        run: "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ",
        ..expected()
    };
    let error = check(&dir, &[owner_public], &decision, &signed, &other).unwrap_err();
    assert_eq!(error.0, Refused::Run, "{}", error.1);
}
