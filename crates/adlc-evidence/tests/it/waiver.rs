use crate::support;
use adlc_evidence::*;
use support::*;

fn not_run(repo: &Repo, step: &str, reason: &str, signer: &Signer) {
    let mut st = statement(&repo.0, step);
    st.predicate.result = StepResult::NotRun {
        reason: reason.into(),
    };
    append_local(&repo.0, TICKET, st, signer).unwrap();
}

fn waiver(repo: &Repo, evidence: Vec<EvidenceRef>) -> Statement {
    let mut st = statement(&repo.0, WAIVER_STEP);
    st.predicate.evidence = evidence;
    st
}

fn refused(result: Result<String, Error>, words: &str) {
    let error = result.expect_err("the waiver must be refused");
    assert!(
        error.message.contains(words),
        "{} {}",
        error.message,
        error.next
    );
}

#[test]
fn person_waiver_binds_the_latest_not_run_statement() {
    let repo = Repo::new();
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    not_run(
        &repo,
        "review",
        "Synthetic missing provider",
        &Signer::Unsigned,
    );
    let target = waiver_target(&repo.0, TICKET, "review").unwrap().unwrap();
    assert_eq!(target.reason, "Synthetic missing provider");
    assert_eq!(target.evidence.name, "waived:review");
    assert_eq!(target.existing, None);
    let commit = append_waiver(
        &repo.0,
        TICKET,
        waiver(&repo, vec![target.evidence.clone()]),
        &Signer::Unsigned,
    )
    .unwrap();
    assert_eq!(actor(&repo.0, &commit).unwrap(), "person");
    assert_eq!(
        approval_source(&repo.0, &commit).unwrap(),
        Some(ApprovalSource::Terminal)
    );
    check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    let again = waiver_target(&repo.0, TICKET, "review").unwrap().unwrap();
    assert_eq!(again.existing.as_deref(), Some(commit.as_str()));
    // A step without a statement, or with a passing one, has nothing to waive.
    assert_eq!(waiver_target(&repo.0, TICKET, "mutation").unwrap(), None);
    assert_eq!(waiver_target(&repo.0, TICKET, "build").unwrap(), None);
}

#[test]
fn the_run_cannot_write_a_waiver() {
    let repo = Repo::new();
    not_run(
        &repo,
        "review",
        "Synthetic missing provider",
        &Signer::Unsigned,
    );
    let target = waiver_target(&repo.0, TICKET, "review").unwrap().unwrap();
    refused(
        append_local(
            &repo.0,
            TICKET,
            waiver(&repo, vec![target.evidence.clone()]),
            &Signer::Unsigned,
        ),
        "Only a person",
    );
    refused(
        append(
            &repo.0,
            TICKET,
            waiver(&repo, vec![target.evidence.clone()]),
            &Signer::Unsigned,
        ),
        "Only a person",
    );
    refused(
        append_express(
            &repo.0,
            TICKET,
            waiver(&repo, vec![target.evidence]),
            &Signer::Unsigned,
        ),
        "Express statements",
    );
    assert_eq!(read_chain(&repo.0, TICKET).unwrap().len(), 1);
}

#[test]
fn a_waiver_must_bind_an_earlier_not_run_statement() {
    let repo = Repo::new();
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "review"),
        &Signer::Unsigned,
    )
    .unwrap();
    let passing = read_chain(&repo.0, TICKET).unwrap()[0].1.clone();
    // The digest of a passing statement of the same step.
    refused(
        append_waiver(
            &repo.0,
            TICKET,
            waiver(
                &repo,
                vec![EvidenceRef {
                    name: "waived:review".into(),
                    digest: sha256(&passing),
                }],
            ),
            &Signer::Unsigned,
        ),
        "bad-waiver",
    );
    not_run(
        &repo,
        "mutation",
        "Synthetic missing tool",
        &Signer::Unsigned,
    );
    let target = waiver_target(&repo.0, TICKET, "mutation").unwrap().unwrap();
    let cases = [
        // No evidence.
        vec![],
        // The right digest under another step.
        vec![EvidenceRef {
            name: "waived:review".into(),
            digest: target.evidence.digest.clone(),
        }],
        // A step that cannot be waived.
        vec![EvidenceRef {
            name: "waived:plan-approval".into(),
            digest: target.evidence.digest.clone(),
        }],
        // A digest that names no statement.
        vec![EvidenceRef {
            name: "waived:mutation".into(),
            digest: sha256(b"synthetic"),
        }],
        // Two entries.
        vec![target.evidence.clone(), target.evidence.clone()],
    ];
    for evidence in cases {
        refused(
            append_waiver(&repo.0, TICKET, waiver(&repo, evidence), &Signer::Unsigned),
            "bad-waiver",
        );
    }
    let mut failing = waiver(&repo, vec![target.evidence.clone()]);
    failing.predicate.result = StepResult::Fail;
    refused(
        append_waiver(&repo.0, TICKET, failing, &Signer::Unsigned),
        "Waiver statements",
    );
    let mut wrong_step = waiver(&repo, vec![target.evidence]);
    wrong_step.predicate.step = "review".into();
    refused(
        append_waiver(&repo.0, TICKET, wrong_step, &Signer::Unsigned),
        "Waiver statements",
    );
    assert_eq!(read_chain(&repo.0, TICKET).unwrap().len(), 2);
}

#[test]
fn a_waiver_cannot_come_before_its_not_run_statement() {
    // The chain check alone, without git: the waiver precedes the not-run bytes.
    let repo = Repo::new();
    let mut missing = statement(&repo.0, "review");
    missing.predicate.result = StepResult::NotRun {
        reason: "Synthetic".into(),
    };
    let missing_bytes = bytes(&missing);
    let mut first = waiver(
        &repo,
        vec![EvidenceRef {
            name: "waived:review".into(),
            digest: sha256(&missing_bytes),
        }],
    );
    first.predicate.previous = None;
    let first_bytes = bytes(&first);
    missing.predicate.previous = Some(sha256(&first_bytes));
    let error = check_statements(TICKET, &[first_bytes, bytes(&missing)], None).unwrap_err();
    assert!(error.message.contains("bad-waiver"), "{}", error.message);
}

#[test]
fn only_a_person_waiver_is_certified() {
    let domain = Domain::parse("example.org").unwrap();
    let valid = HostVerification {
        sha: "0".repeat(40),
        verified: true,
        reason: "valid".into(),
        committer_email: "owner@example.org".into(),
    };
    assert_eq!(
        judge(&valid, &domain, WAIVER_STEP, "person"),
        Outcome::Certified
    );
    for actor in ["run", "express", ""] {
        assert_eq!(
            judge_with_express(&valid, &domain, WAIVER_STEP, actor, true),
            Outcome::EvidenceOnly {
                reason: "waiver-not-by-person".into()
            },
            "{actor}"
        );
    }
}

#[test]
fn an_eval_waiver_is_eval_marked_and_never_person() {
    let repo = Repo::new();
    let eval = Signer::Eval { key: None };
    not_run(&repo, "review", "Synthetic missing provider", &eval);
    let target = waiver_target(&repo.0, TICKET, "review").unwrap().unwrap();
    refused(
        append_waiver(
            &repo.0,
            TICKET,
            waiver(&repo, vec![target.evidence.clone()]),
            &eval,
        ),
        "Waiver statements",
    );
    let commit =
        append_local(&repo.0, TICKET, waiver(&repo, vec![target.evidence]), &eval).unwrap();
    assert_eq!(actor(&repo.0, &commit).unwrap(), "eval");
    let report = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    assert!(report.eval);
    assert_eq!(report.signatures.summary, "eval");
}
