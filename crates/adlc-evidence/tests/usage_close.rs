mod support;
use adlc_evidence::*;
use support::*;

#[test]
fn usage_bytes_are_stored_only_for_new_closes() {
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
    };
    let first = close_run_with_usage(&req, &[], Some(b"first summary"));
    let commit = first.commit.unwrap();
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let evidence_before = git(&repo.0, &["rev-parse", &reference]);
    let chain_before = read_chain(&repo.0, TICKET).unwrap();
    let statement: Statement = serde_json::from_slice(&chain_before.last().unwrap().1).unwrap();
    assert_eq!(statement.predicate.evidence.len(), 1);
    assert_eq!(statement.predicate.evidence[0].name, "usage");
    assert_eq!(
        statement.predicate.evidence[0].digest,
        sha256(b"first summary")
    );
    let second = close_run_with_usage(&req, &[], Some(b"different summary"));
    assert_eq!(second.commit.as_deref(), Some(commit.as_str()));
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), evidence_before);
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), chain_before);
}

#[test]
fn missing_branch_does_not_store_usage_bytes() {
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: Some("missing"),
        signals: &[],
        signer: &Signer::Unsigned,
    };
    let result = close_run_with_usage(&req, &[], Some(b"summary"));
    assert_eq!(result.event, "certificate-skipped");
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn usage_storage_failure_does_not_fail_close() {
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
    };
    let result = close_run_with_usage(&req, &[], Some(b"diff --git synthetic\n"));
    assert_eq!(result.event, "certificate");
    let chain = read_chain(&repo.0, TICKET).unwrap();
    let statement: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert!(statement.predicate.evidence.is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/evidence/"]).is_empty());
}

#[test]
fn closed_chain_with_new_head_does_not_store_usage_bytes() {
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
    };
    close_run_with_usage(&req, &[], Some(b"first summary"))
        .commit
        .unwrap();
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let before = git(&repo.0, &["rev-parse", &reference]);
    repo.commit("later.txt", "new head\n");
    let result = close_run_with_usage(&req, &[], Some(b"different summary"));
    assert_eq!(result.event, "certificate-failed");
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), before);
}

#[test]
fn usage_close_keeps_order_and_retry_certificate() {
    for (existing, eval) in [(false, false), (true, false), (false, true)] {
        let repo = Repo::new();
        let signer = if eval {
            Signer::Eval { key: None }
        } else {
            Signer::Unsigned
        };
        let signals = if existing {
            vec!["existing-work".into()]
        } else {
            vec![]
        };
        let req = CloseRun {
            repo: &repo.0,
            ticket: TICKET,
            branch: None,
            signals: &signals,
            signer: &signer,
        };
        let mut other = put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, b"other").unwrap();
        other.name = if eval { "eval-record" } else { "existing-work" }.into();
        let mut usage =
            put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, b"usage one").unwrap();
        usage.name = "usage".into();
        let report = close_run_with_evidence(&req, &[usage.clone(), other.clone()]);
        let commit = report.commit.expect("close succeeds");
        let chain = read_chain(&repo.0, TICKET).unwrap();
        let st: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
        let expected = if existing || eval {
            vec![other, usage.clone()]
        } else {
            vec![usage.clone()]
        };
        assert_eq!(st.predicate.evidence, expected);
        check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
        usage.digest = sha256(b"new summary");
        let retry = close_run_with_evidence(&req, &[usage]);
        assert_eq!(retry.commit.as_deref(), Some(commit.as_str()));
        assert_eq!(read_chain(&repo.0, TICKET).unwrap(), chain);
    }
}
