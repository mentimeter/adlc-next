mod support;
use adlc_evidence::*;
use sha2::{Digest as _, Sha256};
use support::*;

#[test]
fn three_statements_round_trip() {
    let repo = Repo::new();
    let entries = chain(&repo.0, &Signer::Unsigned);
    assert_eq!(entries.len(), 3);
    let report = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    assert_eq!(
        report.commits,
        entries.iter().map(|e| e.0.clone()).collect::<Vec<_>>()
    );
    for (i, (commit, stored)) in entries.iter().enumerate() {
        assert_eq!(
            *stored,
            git_bytes(&repo.0, &["show", &format!("{commit}:statement.json")], &[])
        );
        let st: Statement = serde_json::from_slice(stored).unwrap();
        assert_eq!(*stored, bytes(&st));
        assert_eq!(st._type, STATEMENT_TYPE);
        assert!(st.predicate_type.starts_with(env!("CARGO_PKG_REPOSITORY")));
        let previous = i
            .checked_sub(1)
            .map(|j| format!("sha256:{:x}", Sha256::digest(&entries[j].1)));
        assert_eq!(st.predicate.previous, previous);
        assert_eq!(
            git(&repo.0, &["ls-tree", "--name-only", commit]),
            "statement.json"
        );
        assert!(
            git(&repo.0, &["show", "-s", "--format=%B", commit]).ends_with("Adlc-Signer: unsigned")
        );
    }
}

#[test]
fn changed_byte_in_first_or_middle_fails() {
    for index in [0, 1] {
        let repo = Repo::new();
        let entries = chain(&repo.0, &Signer::Unsigned);
        let changed = rewrite(&repo.0, &entries, index, false);
        let error = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap_err();
        assert!(error.message.contains(&changed[1]), "{error}");
        assert!(!error.next.is_empty());
    }
}

#[test]
fn changed_byte_in_last_fails_in_key_mode() {
    let repo = Repo::new();
    let Some((signer, verify)) = key(&repo.0) else {
        return;
    };
    let entries = chain(&repo.0, &signer);
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
    for (commit, _) in &entries {
        assert!(
            git(&repo.0, &["show", "-s", "--format=%B", commit])
                .ends_with("Adlc-Signer: local-key")
        );
    }
    let changed = rewrite(&repo.0, &entries, 2, false);
    let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
    assert!(error.message.contains(&changed[0]), "{error}");
}

#[test]
fn unsigned_tip_reports_unsigned() {
    let repo = Repo::new();
    git(&repo.0, &["config", "commit.gpgsign", "true"]);
    let entries = chain(&repo.0, &Signer::Unsigned);
    assert!(
        !check_chain(&repo.0, TICKET, &Verify::Unsigned)
            .unwrap()
            .signed
    );
    let changed = rewrite(&repo.0, &entries, 2, false);
    assert!(
        !check_chain(&repo.0, TICKET, &Verify::Unsigned)
            .unwrap()
            .signed,
        "unsigned value rewrites cannot be authenticated"
    );
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let whitespace = rewrite(&repo.0, &entries, 2, true);
    let error = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap_err();
    assert!(
        error.message.contains(&whitespace[0]),
        "{error}; prior tip {}",
        changed[0]
    );
}

#[test]
fn not_run_has_reason_and_other_results_do_not() {
    let repo = Repo::new();
    let mut st = statement(&repo.0, "second-opinion");
    st.predicate.result = StepResult::NotRun {
        reason: "No provider configured; configure a provider.".into(),
    };
    append(&repo.0, TICKET, st, &Signer::Unsigned).unwrap();
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&entries[0].1).unwrap();
    assert_eq!(value["predicate"]["result"], "not-run");
    assert!(value["predicate"]["reason"].is_string());
    check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    assert!(
        serde_json::to_value(statement(&repo.0, "build")).unwrap()["predicate"]
            .get("reason")
            .is_none()
    );
}
