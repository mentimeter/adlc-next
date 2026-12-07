use crate::support;
use adlc_evidence::*;
use support::*;

fn pushed(repo: &Repo) -> (std::path::PathBuf, Vec<String>) {
    let remote = repo.bare();
    chain(&repo.0, &Signer::Unsigned);
    put_evidence(
        &repo.0,
        TICKET,
        EvidenceKind::TestOutput,
        b"3 checks passed\n",
    )
    .unwrap();
    set_reviewed(&repo.0, TICKET, "HEAD").unwrap();
    git(&repo.0, &["push", "origin", "main"]);
    push(&repo.0, "origin", TICKET).unwrap();
    let objects = git(
        &repo.0,
        &[
            "rev-list",
            "--objects",
            &format!("refs/adlc/cert/{TICKET}"),
            &format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET)),
        ],
    );
    let objects: Vec<_> = objects
        .lines()
        .map(|s| s.split_whitespace().next().unwrap().to_string())
        .collect();
    assert!(!objects.is_empty());
    for object in &objects {
        assert!(
            output(&remote, &["cat-file", "-e", object], &[])
                .status
                .success(),
            "remote must hold {object}"
        );
    }
    (remote, objects)
}

#[test]
fn fresh_clone_holds_no_evidence_objects() {
    let repo = Repo::new();
    let (remote, objects) = pushed(&repo);
    let clone = repo.0.join("clone");
    git(
        &repo.0,
        &[
            "clone",
            "--quiet",
            "--no-local",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    assert_eq!(
        git(
            &clone,
            &["for-each-ref", "--format=%(refname)", "refs/adlc/"]
        ),
        ""
    );
    for object in objects {
        assert!(
            !output(&clone, &["cat-file", "-e", &object], &[])
                .status
                .success(),
            "clone unexpectedly holds {object}"
        );
    }
}

#[test]
fn ref_fetches_by_name() {
    let repo = Repo::new();
    let (remote, _) = pushed(&repo);
    let clone = repo.0.join("clone");
    git(
        &repo.0,
        &[
            "clone",
            "--quiet",
            "--no-local",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let reference = format!("refs/adlc/cert/{TICKET}");
    git(
        &clone,
        &["fetch", "origin", &format!("{reference}:{reference}")],
    );
    assert_eq!(
        check_chain(&clone, TICKET, &Verify::Unsigned)
            .unwrap()
            .commits
            .len(),
        3
    );
}
