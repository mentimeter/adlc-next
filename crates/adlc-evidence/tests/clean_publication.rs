mod support;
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

#[cfg(unix)]
#[test]
fn approve_retry_reuses_local_approval() {
    let repo = Repo::new();
    let remote = repo.bare();
    let hook = remote.join("hooks/pre-receive");
    write_executable(&hook, "#!/bin/sh\nexit 1\n", 0o755);
    let mut approval = statement(&repo.0, "plan-approval");
    approval.predicate.evidence.push(EvidenceRef {
        name: "approved-plan".into(),
        digest: format!("sha256:{}", "a".repeat(64)),
    });
    assert!(append_person(&repo.0, TICKET, approval.clone(), &Signer::Unsigned).is_err());
    let entries = read_chain(&repo.0, TICKET).unwrap();
    assert_eq!(entries.len(), 1);
    std::fs::remove_file(hook).unwrap();
    // A retry may have a fresh timestamp, but covers the same plan and subject.
    approval.predicate.time = "2026-01-02T00:00:00Z".into();
    let retry = append_person(&repo.0, TICKET, approval, &Signer::Unsigned).unwrap();
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), entries);
    assert_eq!(retry, entries[0].0);
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        retry
    );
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
    let before = git(&remote, &["for-each-ref", "refs/adlc/"]);
    write_executable(
        &remote.join("hooks/update"),
        "#!/bin/sh\ncase \"$1\" in refs/adlc/evidence/*) exit 1;; esac\nexit 0\n",
        0o755,
    );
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
    let repo = Repo::new();
    let remote = repo.bare();
    write_executable(
        &remote.join("hooks/pre-receive"),
        "#!/bin/sh\necho push >> pushes\ncat >/dev/null\n",
        0o755,
    );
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
    assert_eq!(
        std::fs::read_to_string(remote.join("pushes"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let entries = read_chain(&repo.0, TICKET).unwrap();
    record();
    publish(&repo.0, TICKET).unwrap();
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), entries);
    assert_eq!(
        std::fs::read_to_string(remote.join("pushes"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
