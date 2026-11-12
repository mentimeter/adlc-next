#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod evidence_support;
mod support;
use adlc_evidence::*;
use evidence_support::*;
use std::process::Command;
#[test]
fn unsigned_verify_warn_succeeds_enforce_fails_without_token() {
    let repo = Repo::new();
    let ticket = "T-00000000000000000000000001";
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![],
        predicate: Predicate {
            ticket: ticket.into(),
            step: "build".into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: "0.0.0".into(),
                policy: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    };
    append(&repo.0, ticket, st, &Signer::Unsigned).unwrap();
    for (mode, code) in [("warn", 0), ("enforce", 1)] {
        let output = Command::new(support::BIN)
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_TOKEN")
            .args(["verify", "--chain", ticket, "--mode", mode])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["summary"], "unsigned");
    }
}
