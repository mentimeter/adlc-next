use crate::support;
use adlc_evidence::*;
use support::*;

#[test]
fn invalid_statement_is_not_written() {
    let repo = Repo::new();
    let mut st = statement(&repo.0, "build");
    st.subject[0].digest.git_commit = "z".repeat(40);
    let result = append(&repo.0, TICKET, st, &Signer::Unsigned);
    assert!(
        git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty(),
        "invalid statement updated the ref"
    );
    assert!(result.unwrap_err().message.contains("bad-subject"));
}

#[test]
fn publish_compares_the_push_destination() {
    let repo = Repo::new();
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    repo.bare();
    push(&repo.0, "origin", TICKET).unwrap();
    let destination = Repo::new();
    let remote = destination.bare();
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            remote.to_str().unwrap(),
        ],
    );
    publish(&repo.0, TICKET).unwrap();
    assert_eq!(
        git(&repo.0, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")])
    );
}

#[cfg(unix)]
#[test]
fn approve_retry_reuses_local_approval() {
    if isolated("clean_publication::approve_retry_reuses_local_approval") {
        return;
    }
    let repo = Repo::new();
    let Some((signer, _)) = key(&repo.0) else {
        return;
    };
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let mut approval = statement(&repo.0, "plan-approval");
    approval.predicate.evidence.push(EvidenceRef {
        name: "approved-plan".into(),
        digest: format!("sha256:{}", "a".repeat(64)),
    });
    assert!(append_person(&repo.0, TICKET, approval.clone(), &signer).is_err());
    let entries = read_chain(&repo.0, TICKET).unwrap();
    assert_eq!(entries.len(), 1);
    git(&remote, &["config", "--unset", "receive.hideRefs"]);
    // A retry may have a fresh timestamp, but covers the same plan and subject.
    approval.predicate.time = "2026-01-02T00:00:00Z".into();
    let retry = append_person(&repo.0, TICKET, approval, &signer).unwrap();
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), entries);
    assert_eq!(retry, entries[0].0);
    assert_eq!(actor(&repo.0, &retry).unwrap(), "person");
    assert!(signature_shaped(&repo.0, &retry).unwrap());
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        retry
    );
}

#[test]
fn changed_approval_is_not_reused() {
    for changed in ["actor", "plan", "subject", "person", "result"] {
        let repo = Repo::new();
        let mut approval = statement(&repo.0, "plan-approval");
        approval.predicate.evidence.push(EvidenceRef {
            name: "approved-plan".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        });
        let mut last = approval.clone();
        if changed == "result" {
            last.predicate.result = StepResult::Fail;
        }
        if changed == "actor" {
            append(&repo.0, TICKET, last, &Signer::Unsigned).unwrap();
        } else {
            append_person(&repo.0, TICKET, last, &Signer::Unsigned).unwrap();
        }
        match changed {
            "plan" => approval.predicate.evidence[0].digest = format!("sha256:{}", "b".repeat(64)),
            "subject" => approval.subject[0].digest.patch_id = Some("c".repeat(40)),
            "person" => {
                git(&repo.0, &["config", "user.email", "other@example.org"]);
            }
            _ => {}
        }
        append_person(&repo.0, TICKET, approval, &Signer::Unsigned).unwrap();
        assert_eq!(read_chain(&repo.0, TICKET).unwrap().len(), 2, "{changed}");
    }
}

#[test]
fn git_approval_retry_does_not_reuse_an_unsigned_approval() {
    if isolated("clean_publication::git_approval_retry_does_not_reuse_an_unsigned_approval") {
        return;
    }
    let repo = Repo::new();
    let mut approval = statement(&repo.0, "plan-approval");
    approval.predicate.evidence.push(EvidenceRef {
        name: "approved-plan".into(),
        digest: format!("sha256:{}", "a".repeat(64)),
    });
    append_person(&repo.0, TICKET, approval.clone(), &Signer::Unsigned).unwrap();
    let Some((signer, _)) = key(&repo.0) else {
        return;
    };
    let signed = append_person(&repo.0, TICKET, approval, &signer).unwrap();
    assert!(signature_shaped(&repo.0, &signed).unwrap());
    assert_eq!(read_chain(&repo.0, TICKET).unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn push_is_atomic() {
    let repo = Repo::new();
    append(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    set_reviewed(&repo.0, TICKET, "HEAD").unwrap();
    put_evidence(&repo.0, TICKET, EvidenceKind::Lesson, b"first\n").unwrap();
    let remote = repo.bare();
    push(&repo.0, "origin", TICKET).unwrap();
    // A diverged destination evidence ref fails the whole atomic push as non-fast-forward.
    let evidence = git(
        &remote,
        &["for-each-ref", "--format=%(refname)", "refs/adlc/evidence/"],
    );
    let reviewed = git(
        &remote,
        &["rev-parse", &format!("refs/adlc/reviewed/{TICKET}")],
    );
    git(&remote, &["update-ref", &evidence, &reviewed]);
    let before = git(&remote, &["for-each-ref", "refs/adlc/"]);
    // Prepare the next local batch without publishing the new statement alone.
    git(&repo.0, &["remote", "remove", "origin"]);
    repo.commit("change.txt", "next\n");
    append(
        &repo.0,
        TICKET,
        statement(&repo.0, "review"),
        &Signer::Unsigned,
    )
    .unwrap();
    set_reviewed(&repo.0, TICKET, "HEAD").unwrap();
    put_evidence(&repo.0, TICKET, EvidenceKind::Lesson, b"second\n").unwrap();
    git(
        &repo.0,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    assert!(push(&repo.0, "origin", TICKET).is_err());
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), before);
}

#[cfg(unix)]
#[test]
fn not_run_pushes_once() {
    if trace_publication("clean_publication::not_run_pushes_once") {
        return;
    }
    let repo = Repo::new();
    repo.bare();
    let record = || {
        for step in ["review", "second-opinion"] {
            not_run(&NotRun {
                repo: &repo.0,
                ticket: TICKET,
                step,
                reason: "No provider; configure one.",
                signals: &[],
                signer: &Signer::Unsigned,
            })
            .unwrap();
        }
    };
    record();
    publish(&repo.0, TICKET).unwrap();
    assert_eq!(publication_push_count(), 1);
    let entries = read_chain(&repo.0, TICKET).unwrap();
    record();
    publish(&repo.0, TICKET).unwrap();
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), entries);
    assert_eq!(publication_push_count(), 1);
}
