mod support;
use adlc_evidence::*;
use support::*;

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
