use crate::support;
use adlc_evidence::*;
use support::*;

const FIRST_USAGE: &[u8] = br#"{"schema":"adlc.usage/1","usage":"first"}"#;
const NEXT_USAGE: &[u8] = br#"{"schema":"adlc.usage/1","usage":"next"}"#;

#[test]
fn canonical_decoded_keys_and_values_reject_known_values() {
    let secret = ["[", "redacted", "]", "opaque", "value"].concat();
    for usage in [
        serde_json::json!({"nested":[secret]}),
        serde_json::json!({secret.clone():"synthetic"}),
    ] {
        let bytes = serde_json::to_vec(&serde_json::json!({"schema":"adlc.usage/1","usage":usage}))
            .unwrap();
        assert!(usage_bytes_safe(&bytes, &[""]));
        assert!(!usage_bytes_safe(&bytes, &[&secret]));
    }
}

#[test]
fn unicode_escaped_known_secret_is_not_stored() {
    let name = "unicode_escaped_known_secret_is_not_stored";
    let secret = ["synthetic", "private", "value"].join("-");
    if std::env::var("ADLC_TEST_USAGE_UNICODE").as_deref() != Ok(name) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("usage_close::{name}"), "--nocapture"])
            .env("ADLC_TEST_USAGE_UNICODE", name)
            .env("GH_TOKEN", &secret)
            .env_remove("GITHUB_TOKEN")
            .env_remove("AI_GATEWAY_API_KEY")
            .env_remove("ADLC_JUDGE_API_KEY")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return;
    }
    let escaped: String = secret
        .bytes()
        .map(|byte| format!("\\u{byte:04x}"))
        .collect();
    let bytes = format!(r#"{{"schema":"adlc.usage/1","usage":"{escaped}"}}"#);
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let result = close_run_with_usage(&req, &[], Some(bytes.as_bytes()));
    assert_eq!(result.event, "certificate");
    let chain = read_chain(&repo.0, TICKET).unwrap();
    let st: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert!(st.predicate.evidence.is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/evidence/"]).is_empty());
}

#[test]
fn duplicate_usage_keys_are_not_stored() {
    let bytes = br#"{"schema":"wrong","schema":"adlc.usage/1","usage":"synthetic"}"#;
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let result = close_run_with_usage(&req, &[], Some(bytes));
    assert_eq!(result.event, "certificate");
    let chain = read_chain(&repo.0, TICKET).unwrap();
    let st: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert!(st.predicate.evidence.is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/evidence/"]).is_empty());
}

#[test]
fn invalid_usage_schema_is_not_stored() {
    for bytes in [
        br#"{"usage":"synthetic"}"#.as_slice(),
        br#"{"schema":"adlc.usage/2"}"#.as_slice(),
        b"not json".as_slice(),
    ] {
        let repo = Repo::new();
        let req = CloseRun {
            repo: &repo.0,
            ticket: TICKET,
            branch: None,
            signals: &[],
            signer: &Signer::Unsigned,
            namespace: adlc_evidence::Namespace::Adlc,
        };
        let result = close_run_with_usage(&req, &[], Some(bytes));
        assert_eq!(result.event, "certificate");
        let chain = read_chain(&repo.0, TICKET).unwrap();
        let st: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
        assert!(st.predicate.evidence.is_empty());
        assert!(git(&repo.0, &["for-each-ref", "refs/adlc/evidence/"]).is_empty());
    }
}

#[test]
fn escaped_known_secret_is_not_stored_by_close() {
    let name = "escaped_known_secret_is_not_stored_by_close";
    let secret = ["synthetic", "quoted\\\"value", "private"].join("-");
    if std::env::var("ADLC_TEST_USAGE_BOUNDARY").as_deref() != Ok(name) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("usage_close::{name}"), "--nocapture"])
            .env("ADLC_TEST_USAGE_BOUNDARY", name)
            .env("GH_TOKEN", &secret)
            .env_remove("GITHUB_TOKEN")
            .env_remove("AI_GATEWAY_API_KEY")
            .env_remove("ADLC_JUDGE_API_KEY")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return;
    }
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let bytes = serde_json::json!({"schema":"adlc.usage/1","usage":secret}).to_string();
    let result = close_run_with_usage(&req, &[], Some(bytes.as_bytes()));
    assert_eq!(result.event, "certificate");
    let chain = read_chain(&repo.0, TICKET).unwrap();
    let st: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert!(st.predicate.evidence.is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/evidence/"]).is_empty());
}

#[test]
fn signing_failure_after_usage_storage_leaves_no_certificate() {
    let repo = Repo::new();
    let signer = Signer::Eval {
        key: Some(repo.0.join("missing-key")),
    };
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &signer,
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let result = close_run_with_usage(&req, &[], Some(FIRST_USAGE));
    assert_eq!(result.event, "certificate-failed");
    assert!(result.commit.is_none());
    assert!(!result.message.is_empty());
    assert!(!result.next.is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/cert/"]).is_empty());
    assert!(!git(&repo.0, &["for-each-ref", "refs/adlc/evidence/"]).is_empty());
}

#[test]
fn usage_bytes_are_stored_only_for_new_closes() {
    let repo = Repo::new();
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let first = close_run_with_usage(&req, &[], Some(FIRST_USAGE));
    let commit = first.commit.unwrap();
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let evidence_before = git(&repo.0, &["rev-parse", &reference]);
    let chain_before = read_chain(&repo.0, TICKET).unwrap();
    let statement: Statement = serde_json::from_slice(&chain_before.last().unwrap().1).unwrap();
    assert_eq!(statement.predicate.evidence.len(), 1);
    assert_eq!(statement.predicate.evidence[0].name, "usage");
    assert_eq!(statement.predicate.evidence[0].digest, sha256(FIRST_USAGE));
    let second = close_run_with_usage(&req, &[], Some(NEXT_USAGE));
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
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let result = close_run_with_usage(&req, &[], Some(FIRST_USAGE));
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
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    git(&repo.0, &["update-ref", &reference, &head]);
    let result = close_run_with_usage(&req, &[], Some(FIRST_USAGE));
    assert_eq!(result.event, "certificate");
    let chain = read_chain(&repo.0, TICKET).unwrap();
    let statement: Statement = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert!(statement.predicate.evidence.is_empty());
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), head);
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
        namespace: adlc_evidence::Namespace::Adlc,
    };
    close_run_with_usage(&req, &[], Some(FIRST_USAGE))
        .commit
        .unwrap();
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let before = git(&repo.0, &["rev-parse", &reference]);
    repo.commit("later.txt", "new head\n");
    let result = close_run_with_usage(&req, &[], Some(NEXT_USAGE));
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
            namespace: adlc_evidence::Namespace::Adlc,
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
