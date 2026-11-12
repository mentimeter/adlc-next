mod support;
use adlc_evidence::*;
use sha2::{Digest as _, Sha256};
use support::*;

#[test]
fn content_addressed_and_preserves_previous_files() {
    let repo = Repo::new();
    let data = b"synthetic test summary\n";
    let evidence = put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, data).unwrap();
    assert_eq!(evidence.name, "test-output");
    let hex = format!("{:x}", Sha256::digest(data));
    assert_eq!(evidence.digest, format!("sha256:{hex}"));
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let tip = git(&repo.0, &["rev-parse", &reference]);
    assert_eq!(
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, data).unwrap(),
        evidence
    );
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), tip);
    put_evidence(
        &repo.0,
        TICKET,
        EvidenceKind::ReviewerAnswer,
        b"No findings.\n",
    )
    .unwrap();
    assert_eq!(
        git_bytes(
            &repo.0,
            &["show", &format!("{reference}:sha256/{hex}")],
            &[]
        ),
        data
    );
    assert_eq!(
        git(&repo.0, &["ls-tree", "-r", "--name-only", &reference])
            .lines()
            .count(),
        2
    );
    assert!(git(&repo.0, &["status", "--porcelain"]).is_empty());
}

#[test]
fn diff_copy_is_refused() {
    let repo = Repo::new();
    for data in [
        b"diff --git a/a b/a\n".as_slice(),
        b"summary\r\ndiff --git a/a b/a\r\n",
    ] {
        let error = put_evidence(&repo.0, TICKET, EvidenceKind::Transcript, data).unwrap_err();
        assert!(error.message.contains("diff"));
        assert!(!error.next.is_empty());
    }
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn shard_vector() {
    assert_eq!(shard("abc"), "ba");
    assert_eq!(
        shard(TICKET),
        format!("{:x}", Sha256::digest(TICKET.as_bytes()))[..2]
    );
}

#[test]
fn close_is_idempotent_and_signal_selects_certificate() {
    let repo = Repo::new();
    let signals = vec!["behavior-change".into()];
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &signals,
        signer: &Signer::Unsigned,
    };
    let first = close_run(&req);
    assert_eq!(first.event, "certificate");
    assert!(!first.pushed);
    assert!(first.next.contains("git push origin"));
    let second = close_run(&req);
    assert_eq!(first.commit, second.commit);
    let entries = read_chain(&repo.0, TICKET).unwrap();
    assert_eq!(entries.len(), 1);
    let st: Statement = serde_json::from_slice(&entries[0].1).unwrap();
    assert_eq!(st.predicate.step, "certificate");
    assert_eq!(st.predicate.signals, signals);
    assert_eq!(st.predicate.time.len(), 20);
    assert!(st.predicate.time.ends_with('Z'));
}

#[test]
fn close_keeps_signals_from_earlier_statements() {
    let repo = Repo::new();
    let mut plan = statement(&repo.0, "plan");
    plan.predicate.signals = vec!["trust-root-change".into()];
    append(&repo.0, TICKET, plan, &Signer::Unsigned).unwrap();
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
    });
    assert_eq!(report.event, "certificate", "{report:?}");
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let st: Statement = serde_json::from_slice(&entries.last().unwrap().1).unwrap();
    assert_eq!(st.predicate.step, "certificate");
    assert_eq!(st.predicate.signals, ["trust-root-change"]);
}

#[test]
fn close_union_keeps_request_order_and_dedupes() {
    let repo = Repo::new();
    let mut plan = statement(&repo.0, "plan");
    plan.predicate.signals = vec!["a".into(), "b".into()];
    append(&repo.0, TICKET, plan, &Signer::Unsigned).unwrap();
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &["b".into(), "c".into()],
        signer: &Signer::Unsigned,
    });
    assert_eq!(report.event, "certificate", "{report:?}");
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let st: Statement = serde_json::from_slice(&entries.last().unwrap().1).unwrap();
    assert_eq!(st.predicate.step, "certificate");
    assert_eq!(st.predicate.signals, ["b", "c", "a"]);
}

#[test]
fn close_pushes_without_running_pre_push_hook() {
    let repo = Repo::new();
    let remote = repo.bare();
    let hooks = repo.0.join(".git/hooks");
    git(
        &repo.0,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let hook = hooks.join("pre-push");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(
        !output(&repo.0, &["push", "origin", "main"], &[])
            .status
            .success(),
        "the hook must reject a normal push"
    );
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
    });
    assert!(report.pushed, "{report:?}");
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        report.commit.unwrap()
    );
}
