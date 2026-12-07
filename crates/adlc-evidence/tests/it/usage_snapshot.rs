use crate::support;
use adlc_evidence::*;
use support::*;

#[test]
fn usage_and_report_use_the_same_captured_chain_after_ref_moves() {
    let repo = Repo::new();
    let mut evidence = put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, b"usage").unwrap();
    evidence.name = "usage".into();
    let mut closing = statement(&repo.0, "minimal");
    closing.predicate.evidence.push(evidence);
    append_local(&repo.0, TICKET, closing, &Signer::Unsigned).unwrap();
    let entries = read_chain(&repo.0, TICKET).unwrap();
    git(
        &repo.0,
        &["update-ref", "-d", &format!("refs/adlc/cert/{TICKET}")],
    );
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "minimal"),
        &Signer::Unsigned,
    )
    .unwrap();
    let report =
        check_chain_entries_with_express(&repo.0, TICKET, &Verify::Unsigned, &entries, false)
            .unwrap();
    assert_eq!(report.commits, vec![entries[0].0.clone()]);
    assert_eq!(
        check_usage_entries(&repo.0, TICKET, &entries).unwrap(),
        UsageCheck::Checked
    );
}
