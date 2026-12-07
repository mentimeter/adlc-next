//! A plan approval of the human gate policy carries `Adlc-Actor: policy` and
//! `Adlc-Approver: rules` (contract §9.3). It is never a person's approval.
use crate::support;
use adlc_evidence::*;
use support::*;

#[test]
fn a_policy_approval_names_its_actor_and_approver() {
    let repo = Repo::new();
    let commit = append_policy(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Unsigned,
        Approver::Rules,
    )
    .unwrap();
    assert_eq!(actor(&repo.0, &commit).unwrap(), "policy");
    assert_eq!(approver(&repo.0, &commit).unwrap(), Some(Approver::Rules));
    assert_eq!(approval_source(&repo.0, &commit).unwrap(), None);
    let message = String::from_utf8(
        adlc_conformance::test_env::git()
            .current_dir(&repo.0)
            .args(["show", "-s", "--format=%B", &commit])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        message.ends_with("Adlc-Actor: policy\nAdlc-Approver: rules\nAdlc-Signer: unsigned\n\n"),
        "{message:?}"
    );
    check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
}

#[test]
fn a_policy_statement_is_only_a_real_plan_approval() {
    let repo = Repo::new();
    for step in ["build", WAIVER_STEP] {
        let error = append_policy(
            &repo.0,
            TICKET,
            statement(&repo.0, step),
            &Signer::Unsigned,
            Approver::Rules,
        )
        .unwrap_err();
        assert!(
            error.message.contains("Policy statements"),
            "{step}: {error}"
        );
    }
    let error = append_policy(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Eval { key: None },
        Approver::Rules,
    )
    .unwrap_err();
    assert!(error.message.contains("Policy statements"), "{error}");
    assert!(read_chain(&repo.0, TICKET).unwrap().is_empty());
}

#[test]
fn other_actors_have_no_approver() {
    let repo = Repo::new();
    let commit = append_express(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Unsigned,
    )
    .unwrap();
    assert_eq!(actor(&repo.0, &commit).unwrap(), "express");
    assert_eq!(approver(&repo.0, &commit).unwrap(), None);
}

#[test]
fn a_model_approval_names_the_model_approver() {
    let repo = Repo::new();
    let commit = append_policy(
        &repo.0,
        TICKET,
        statement(&repo.0, "plan-approval"),
        &Signer::Unsigned,
        Approver::Model,
    )
    .unwrap();
    assert_eq!(actor(&repo.0, &commit).unwrap(), "policy");
    assert_eq!(approver(&repo.0, &commit).unwrap(), Some(Approver::Model));
    let message = String::from_utf8(
        adlc_conformance::test_env::git()
            .current_dir(&repo.0)
            .args(["show", "-s", "--format=%B", &commit])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        message.ends_with("Adlc-Actor: policy\nAdlc-Approver: model\nAdlc-Signer: unsigned\n\n"),
        "{message:?}"
    );
    check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
}

#[test]
fn approver_values_parse_exactly() {
    assert_eq!(Approver::parse("rules"), Some(Approver::Rules));
    assert_eq!(Approver::parse("model"), Some(Approver::Model));
    for text in ["", "Model", "person", "model ", "rules,model"] {
        assert_eq!(Approver::parse(text), None, "{text:?}");
    }
}
