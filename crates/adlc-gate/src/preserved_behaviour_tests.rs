use crate::{
    CiCheck, CiState, Comment, Comments, Input, Mode, Report, SafeGit, Verdict, bots, verify,
};
use adlc_conformance::repo::Repo;
use adlc_evidence::*;
use serde_json::{Value, json};
use std::path::Path;

const ID: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

fn subject(repo: &Path, head: &str, base: Option<&str>) -> Result<Digest, Error> {
    adlc_evidence::subject(repo, head, base.map(|base| Change { base, run: ID }))
}

struct Host(pub &'static str);
impl HostVerifier for Host {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Ok(HostVerification {
            sha: sha.into(),
            verified: true,
            reason: "valid".into(),
            committer_email: self.0.into(),
        })
    }
}

const STEPS: &[&str] = &[
    "plan-approval",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];
const SPEC: &str = "# Synthetic refactor\n\n## Intent\nRename a helper and keep the behavior.\n\n## Done when\n1. The answer returns 42.\n\n## Behavior choices\n- No new test: The change renames a private helper and keeps every behavior.\n- Keeps: The answer returns 42.\n\n## Out of scope\n- Other changes.\n\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---\n\n## Appendix\n\n### Checks\nCheck 1: `git status`\n";
const BASE_TEST: &str = "#[test]\nfn answer() { assert_eq!(42, 42); }\n";

struct HostWithCi {
    ci: Vec<CiCheck>,
    author: Option<&'static str>,
}
impl HostWithCi {
    fn new(ci: Vec<CiCheck>) -> Self {
        Self {
            ci,
            author: Some("writer"),
        }
    }
}
impl Comments for HostWithCi {
    fn author(&self) -> Result<Option<String>, Error> {
        Ok(Some("synthetic-bot".into()))
    }
    fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
        Ok(vec![])
    }
    fn create(&self, _: u64, _: &str) -> Result<(), Error> {
        Ok(())
    }
    fn edit(&self, _: u64, _: &str) -> Result<(), Error> {
        Ok(())
    }
    fn pull_request(&self, _: u64) -> Result<bots::PullRequest, Error> {
        let author = self.author.ok_or_else(|| Error {
            message: "Synthetic host without the author.".into(),
            next: "Synthetic.".into(),
        })?;
        Ok(bots::PullRequest {
            author: bots::Account {
                login: author.into(),
                bot: false,
            },
            head: String::new(),
            commits: vec![],
        })
    }
    fn ci_checks(&self, _commit: &str) -> Result<Vec<CiCheck>, Error> {
        Ok(self.ci.clone())
    }
}

struct Fixture {
    repo: Repo,
    base: String,
    proof: String,
    head: String,
    ticket: Value,
    approval_spec: String,
    proof_value: Option<Value>,
    tests_review: Option<Value>,
    review_with_tests: bool,
    person: bool,
    approver: Option<Approver>,
    mutation_off: bool,
    steps: &'static [&'static str],
    ci: Vec<CiCheck>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_config(r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#)
    }
    fn with_config(config: &str) -> Self {
        Self::with_config_and(config, false)
    }
    fn with_config_and(config: &str, weaken_at_recorded: bool) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(format!(".adlc/changes/{ID}"))).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        std::fs::create_dir_all(repo.0.join("src")).unwrap();
        repo.commit(".adlc/config.json", config);
        repo.commit("tests/behavior.rs", BASE_TEST);
        let base = repo.commit("src/lib.rs", "pub fn answer() -> u8 { 42 }\n");
        if weaken_at_recorded {
            repo.commit("tests/behavior.rs", "#[test]\nfn answer() {}\n");
        }
        let recorded = repo.commit(
            "src/lib.rs",
            "fn value() -> u8 { 42 }\npub fn answer() -> u8 { value() }\n",
        );
        let patch = subject(&repo.0, &recorded, Some(&base))
            .unwrap()
            .patch_id
            .unwrap();
        let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic refactor","request":{"text":"Rename a helper and keep the behavior","source":{"kind":"retroactive","ref":null}},"scope":["src/**"],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"},{"id":"retroactive","from":"diff","reason":"Existing commits"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}},"retroactive":{"base":base,"baseRef":"refs/remotes/origin/HEAD","head":recorded,"patchId":patch,"commitCount":1,"commits":[{"sha":recorded,"subject":"Synthetic refactor"}],"owner":{"kind":"runner","reason":"no-open-pull-request","head":recorded,"readAt":"2026-11-12T00:00:00Z"},"intent":{"source":"commits"}}});
        adlc_ticket::ticket::from_bytes(&serde_json::to_vec(&ticket).unwrap(), ID).unwrap();
        let spec_path = format!(".adlc/changes/{ID}/spec.md");
        let ticket_path = format!(".adlc/changes/{ID}/ticket.json");
        repo.commit(&spec_path, SPEC);
        let proof = repo.commit(&ticket_path, &ticket.to_string());
        let proof_value = json!({
            "schema":"adlc.base-proof/1", "base":ticket["retroactive"]["base"], "head":proof,
            "command":"cargo test --offline", "scope":null, "testPaths":[], "testPathCount":0,
            "runA":0, "runB":null, "runC":null, "kind":"preserved-behaviour",
            "runATests":true, "runAControl":"configured"
        });
        Self {
            repo,
            base,
            proof: proof.clone(),
            head: proof,
            ticket,
            approval_spec: SPEC.into(),
            proof_value: Some(proof_value),
            tests_review: Some(json!({
                "schema":"adlc.tests-review/1",
                "behaviours":[{"behaviour":"The answer returns 42.","preserved":true}],
                "testWeakened":false
            })),
            review_with_tests: true,
            person: true,
            approver: None,
            mutation_off: false,
            steps: STEPS,
            ci: vec![],
        }
    }
    fn store(&self, value: &Value, name: &str) -> EvidenceRef {
        let mut evidence = put_evidence(
            &self.repo.0,
            ID,
            EvidenceKind::TestOutput,
            &serde_json::to_vec(value).unwrap(),
        )
        .unwrap();
        evidence.name = name.into();
        evidence
    }
    fn report_with(&self, host: &dyn Comments) -> Report {
        verify(
            Input {
                base: &self.base,
                head: &self.head,
                pr: 7,
                mode: Some(Mode::Enforce),
                redactor: &Secret::new(String::new()),
            },
            &SafeGit(self.repo.0.clone()),
            &Host("author@example.org"),
            host,
        )
    }
    fn chain(&self) {
        reuse_object_reads(|| self.chain_in_scope());
    }
    fn chain_in_scope(&self) {
        let approval_spec = adlc_ticket::spec::parse(&self.approval_spec).unwrap();
        let approval = adlc_ticket::approval::covered_ticket(&approval_spec, &self.ticket).hash();
        let mut resigner = Resigner::new(&self.repo.0);
        for step in self.steps {
            let at = if *step == "base-proof" {
                &self.proof
            } else {
                &self.head
            };
            let mut st = Statement {
                _type: STATEMENT_TYPE.into(),
                subject: vec![Subject {
                    name: "change".into(),
                    digest: subject(&self.repo.0, at, Some(&self.base)).unwrap(),
                }],
                predicate_type: PREDICATE_TYPE.into(),
                predicate: Predicate {
                    eval: false,
                    ticket: ID.into(),
                    step: (*step).into(),
                    result: StepResult::Pass,
                    signals: vec!["behavior-change".into(), "retroactive".into()],
                    reviewers: if *step == "review" {
                        let mut reviewers = vec![Reviewer {
                            id: "spec-diff".into(),
                            model: "synthetic".into(),
                            confirmed: 0,
                            dismissed: 0,
                            needs_person: 0,
                            follow_ups: 0,
                        }];
                        if self.review_with_tests {
                            reviewers.push(Reviewer {
                                id: "tests".into(),
                                model: "synthetic".into(),
                                confirmed: 0,
                                dismissed: 0,
                                needs_person: 0,
                                follow_ups: 0,
                            });
                        }
                        reviewers
                    } else {
                        vec![]
                    },
                    missing_capabilities: vec![],
                    evidence: if *step == "plan-approval" {
                        vec![EvidenceRef {
                            name: "approved-plan".into(),
                            digest: approval.clone(),
                        }]
                    } else {
                        vec![]
                    },
                    tool: Tool {
                        version: "0.0.0".into(),
                        policy: None,
                        build: None,
                    },
                    previous: None,
                    time: "2026-11-12T00:00:00Z".into(),
                },
            };
            if *step == "base-proof"
                && let Some(value) = &self.proof_value
            {
                st.predicate.evidence.push(self.store(value, "base-proof"));
            }
            if *step == "review"
                && let Some(value) = &self.tests_review
            {
                st.predicate
                    .evidence
                    .push(self.store(value, TESTS_REVIEW_EVIDENCE));
            }
            if *step == "mutation" && self.mutation_off {
                let tree = subject(&self.repo.0, &self.head, Some(&self.base))
                    .unwrap()
                    .git_tree;
                let record = json!({
                    "schema":"adlc.mutation-off/1", "source":"personal", "tree":tree,
                    "mutants":2, "files":1
                });
                st.predicate.result = StepResult::NotRun {
                    reason: MUTATION_OFF_REASON.into(),
                };
                st.predicate
                    .evidence
                    .push(self.store(&record, MUTATION_OFF_EVIDENCE));
            }
            if matches!(*step, "base-proof" | "certificate") {
                let mut work = self.ticket["retroactive"].clone();
                work["schema"] = json!("adlc.retroactive/1");
                st.predicate.evidence.push(self.store(&work, "retroactive"));
            }
            let commit = if *step == "plan-approval" {
                if self.person {
                    append_person(&self.repo.0, ID, st, &Signer::Unsigned)
                } else {
                    append_policy(
                        &self.repo.0,
                        ID,
                        st,
                        &Signer::Unsigned,
                        self.approver.unwrap_or(Approver::Github),
                    )
                }
            } else {
                append(&self.repo.0, ID, st, &Signer::Unsigned)
            }
            .unwrap();
            resigner.sign(&commit, &format!("refs/adlc/cert/{ID}"));
        }
    }
    fn report(&self) -> Report {
        self.report_with(&HostWithCi::new(self.ci.clone()))
    }
    fn fails(&self, finding: &str) {
        let report = self.report();
        assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
        assert!(report.text.contains(finding), "{}", report.text);
    }
    /// Certifies the current head, advances the base with an unrelated commit, and merges it
    /// cleanly into the branch as an update merge. Returns the certified commit id.
    fn certify_then_update_merge(&mut self) -> String {
        let certified = self.head.clone();
        self.chain();
        adlc_conformance::repo::git(
            &self.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &self.base],
        );
        self.base = self
            .repo
            .commit("upstream.md", "# Independent base change\n");
        adlc_conformance::repo::git(&self.repo.0, &["checkout", "--quiet", "main"]);
        adlc_conformance::repo::git(
            &self.repo.0,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "--no-gpg-sign",
                "-m",
                "Merge synthetic base",
                &self.base,
            ],
        );
        self.head = adlc_conformance::repo::git(&self.repo.0, &["rev-parse", "HEAD"]);
        certified
    }
}

fn row_pass() {
    let f = Fixture::new();
    f.chain();
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains(
            "No new test was required for this approved behaviour-preserving change; base-proof ran the base tests."
        ),
        "{}",
        report.text
    );
}

fn row_pass_mutation_off() {
    let mut f = Fixture::new();
    f.mutation_off = true;
    f.chain();
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

fn row_pass_required_ci() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    f.ci = vec![CiCheck {
        name: "ci-test".into(),
        commit: f.head.clone(),
        state: CiState::Passed,
    }];
    f.chain();
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

fn row_fail_auto_approval() {
    let mut f = Fixture::new();
    f.person = false;
    f.approver = Some(Approver::Github);
    f.chain();
    f.fails("automatic approval by the pull request author does not count");
}

fn row_fail_changed_approval_digest() {
    let mut f = Fixture::new();
    f.approval_spec = SPEC.replace(
        "- Keeps: The answer returns 42.",
        "- Keeps: A different behavior returns 1.",
    );
    f.chain();
    f.fails("Plan approval does not cover the current spec and decisions");
}

fn row_fail_approval_after_proof() {
    let mut f = Fixture::new();
    f.steps = &[
        "base-proof",
        "plan-approval",
        "build",
        "static-checks",
        "mutation",
        "review",
        "certificate",
    ];
    f.chain();
    f.fails("comes before the proof");
}

fn row_fail_missing_proof_evidence() {
    let mut f = Fixture::new();
    f.proof_value = None;
    f.chain();
    f.fails("Missing or invalid base-proof evidence for the preserved-behaviour route");
}

fn row_fail_wrong_proof_kind() {
    let mut f = Fixture::new();
    f.proof_value.as_mut().unwrap()["kind"] = json!("test-report");
    f.chain();
    f.fails("Missing or invalid base-proof evidence for the preserved-behaviour route");
}

fn row_fail_weakened_old_test() {
    let mut f = Fixture::new();
    // A change after the recorded head weakens a test that exists at the recorded head.
    f.head = f
        .repo
        .commit("tests/behavior.rs", "#[test]\nfn answer() {}\n");
    f.proof = f.head.clone();
    f.proof_value.as_mut().unwrap()["head"] = json!(f.proof);
    f.chain();
    f.fails("refuses tests in B..HEAD that are deleted, renamed or changed beyond an append");
}

fn row_fail_weakened_old_test_before_head() {
    let f = Fixture::with_config_and(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
        true,
    );
    f.chain();
    f.fails("refuses tests in B..HEAD that are deleted, renamed or changed beyond an append");
}

fn row_fail_scope_outside_approval() {
    let mut f = Fixture::new();
    std::fs::create_dir_all(f.repo.0.join("docs")).unwrap();
    f.head = f.repo.commit("docs/note.md", "Synthetic note\n");
    f.proof = f.head.clone();
    f.proof_value.as_mut().unwrap()["head"] = json!(f.proof);
    f.chain();
    f.fails("refuses changes outside the approved plan scope");
}

fn row_fail_tests_review_missing() {
    let mut f = Fixture::new();
    f.tests_review = None;
    f.chain();
    f.fails("needs the `tests` reviewer's signed `tests-review` result");
}

fn row_fail_tests_review_no_tests_reviewer() {
    let mut f = Fixture::new();
    f.review_with_tests = false;
    f.chain();
    f.fails("needs the `tests` reviewer; run review with the tests reviewer");
}

fn row_fail_tests_review_unpreserved_behaviour() {
    let mut f = Fixture::new();
    f.tests_review.as_mut().unwrap()["behaviours"][0]["preserved"] = json!(false);
    f.chain();
    f.fails("does not cover each kept behaviour as preserved");
}

fn row_fail_tests_review_weakened_test() {
    let mut f = Fixture::new();
    f.tests_review.as_mut().unwrap()["testWeakened"] = json!(true);
    f.chain();
    f.fails("reported that a test was weakened");
}

fn row_fail_required_ci_failed() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    f.ci = vec![CiCheck {
        name: "ci-test".into(),
        commit: f.head.clone(),
        state: CiState::Failed,
    }];
    f.chain();
    f.fails("needs the trusted base's required CI check `ci-test` on the certified commit");
}

fn row_fail_required_ci_missing() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    f.ci = vec![];
    f.chain();
    f.fails("needs the trusted base's required CI check `ci-test` on the certified commit");
}

fn row_pass_required_ci_on_update_merge() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    let certified = f.certify_then_update_merge();
    // Simulate CI cancelled on the certified commit after base-sync pushed the update merge,
    // while CI passed on the update merge head.
    f.ci = vec![
        CiCheck {
            name: "ci-test".into(),
            commit: certified,
            state: CiState::Failed,
        },
        CiCheck {
            name: "ci-test".into(),
            commit: f.head.clone(),
            state: CiState::Passed,
        },
    ];
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

fn row_pass_required_ci_certified_while_update_merge_pending() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    let certified = f.certify_then_update_merge();
    f.ci = vec![
        CiCheck {
            name: "ci-test".into(),
            commit: certified,
            state: CiState::Passed,
        },
        CiCheck {
            name: "ci-test".into(),
            commit: f.head.clone(),
            state: CiState::Pending,
        },
    ];
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

fn row_fail_required_ci_failed_on_update_merge() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    let certified = f.certify_then_update_merge();
    f.ci = vec![
        CiCheck {
            name: "ci-test".into(),
            commit: certified,
            state: CiState::Passed,
        },
        CiCheck {
            name: "ci-test".into(),
            commit: f.head.clone(),
            state: CiState::Failed,
        },
    ];
    f.fails("but it failed there");
}

fn row_fail_required_ci_pending_on_update_merge_after_certified_cancelled() {
    let mut f = Fixture::with_config(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["ci-test"]}}"#,
    );
    let certified = f.certify_then_update_merge();
    f.ci = vec![
        CiCheck {
            name: "ci-test".into(),
            commit: certified,
            state: CiState::Failed,
        },
        CiCheck {
            name: "ci-test".into(),
            commit: f.head.clone(),
            state: CiState::Pending,
        },
    ];
    f.fails("but it has not finished");
}

/// A retroactive plan whose preserved-behaviour line is ignored by ADLC because it lists a
/// changed test in `## Changed tests`, with the normal proof ADLC records for that run.
fn ignored_route_plan_changed_tests(f: &mut Fixture) {
    f.approval_spec = SPEC.replace(
        "## Quality repairs\nNone.",
        "## Quality repairs\nNone.\n\n## Changed tests\n- `tests/behavior.rs`: the assertion follows the behavior.",
    );
    f.repo.commit(
        "tests/behavior.rs",
        "#[test]\nfn answer() { assert_eq!(42, 42); }\n#[test]\nfn extra() { assert_eq!(42, 42); }\n",
    );
    let spec_path = format!(".adlc/changes/{ID}/spec.md");
    let head = f.repo.commit(&spec_path, &f.approval_spec);
    f.head = head.clone();
    f.proof = head;
    f.proof_value.as_mut().unwrap()["head"] = json!(f.proof);
    f.proof_value.as_mut().unwrap()["kind"] = json!("test-report");
}

fn row_pass_ignored_route_changed_tests() {
    let mut f = Fixture::new();
    ignored_route_plan_changed_tests(&mut f);
    f.chain();
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        !report.text.contains("preserved-behaviour route"),
        "{}",
        report.text
    );
}

fn row_pass_ignored_route_branch_tests() {
    let mut f = Fixture::with_config_and(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
        true,
    );
    f.proof_value.as_mut().unwrap()["kind"] = json!("test-report");
    f.chain();
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        !report.text.contains("preserved-behaviour route"),
        "{}",
        report.text
    );
}

fn row_pass_ignored_route_github_approval() {
    let mut f = Fixture::new();
    ignored_route_plan_changed_tests(&mut f);
    f.person = false;
    f.approver = Some(Approver::Github);
    f.chain();
    let report = f.report();
    // The fixture records no gate-record, so the policy approval cannot close the run. The
    // ignored route must not be the reason it fails.
    assert!(
        report.text.contains("has no gate-record"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("`- No new test:`"), "{}", report.text);
    assert!(
        !report
            .text
            .contains("automatic approval by the pull request author does not count"),
        "{}",
        report.text
    );
}

fn row_fail_ignored_route_h_head_weakening() {
    let mut f = Fixture::new();
    f.head = f
        .repo
        .commit("tests/behavior.rs", "#[test]\nfn answer() {}\n");
    f.proof = f.head.clone();
    f.proof_value.as_mut().unwrap()["head"] = json!(f.proof);
    f.proof_value.as_mut().unwrap()["kind"] = json!("test-report");
    f.chain();
    f.fails("Missing or invalid base-proof evidence for the preserved-behaviour route");
}

#[test]
fn preserved_behaviour_route_checks_each_condition() {
    type Row = (&'static str, fn());
    let rows: &[Row] = &[
        ("pass", row_pass),
        ("pass mutation off", row_pass_mutation_off),
        ("pass required CI", row_pass_required_ci),
        ("auto approval", row_fail_auto_approval),
        ("changed approval digest", row_fail_changed_approval_digest),
        ("approval after proof", row_fail_approval_after_proof),
        ("missing proof evidence", row_fail_missing_proof_evidence),
        ("wrong proof kind", row_fail_wrong_proof_kind),
        ("weakened old test after head", row_fail_weakened_old_test),
        (
            "weakened old test in B..H",
            row_fail_weakened_old_test_before_head,
        ),
        ("scope outside approval", row_fail_scope_outside_approval),
        ("tests review missing", row_fail_tests_review_missing),
        (
            "tests reviewer missing",
            row_fail_tests_review_no_tests_reviewer,
        ),
        (
            "unpreserved behaviour",
            row_fail_tests_review_unpreserved_behaviour,
        ),
        ("weakened test verdict", row_fail_tests_review_weakened_test),
        ("required CI failed", row_fail_required_ci_failed),
        ("required CI missing", row_fail_required_ci_missing),
        (
            "pass required CI on update merge",
            row_pass_required_ci_on_update_merge,
        ),
        (
            "pass required CI certified while update merge pending",
            row_pass_required_ci_certified_while_update_merge_pending,
        ),
        (
            "required CI failed on update merge",
            row_fail_required_ci_failed_on_update_merge,
        ),
        (
            "required CI pending on update merge after certified cancelled",
            row_fail_required_ci_pending_on_update_merge_after_certified_cancelled,
        ),
        (
            "ignored route changed tests",
            row_pass_ignored_route_changed_tests,
        ),
        (
            "ignored route branch tests",
            row_pass_ignored_route_branch_tests,
        ),
        (
            "ignored route GitHub approval",
            row_pass_ignored_route_github_approval,
        ),
        (
            "ignored route H..HEAD weakening",
            row_fail_ignored_route_h_head_weakening,
        ),
    ];
    for (name, run) in rows {
        let result = std::panic::catch_unwind(*run);
        if let Err(payload) = result {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("synthetic failure");
            panic!("{name}: {message}");
        }
    }
}

/// Gives statement commits a synthetic `gpgsig` header and moves a ref to each signed commit.
struct Resigner {
    repo: std::path::PathBuf,
}

impl Resigner {
    fn new(repo: &Path) -> Self {
        Self {
            repo: repo.to_path_buf(),
        }
    }

    fn sign(&mut self, commit: &str, reference: &str) {
        let raw = adlc_conformance::test_env::git_in(&self.repo, &["cat-file", "commit", commit])
            .unwrap();
        let raw = raw.replacen("\n\n", "\ngpgsig synthetic-signature\n\n", 1);
        let signed = adlc_conformance::test_env::git_in_with_input(
            &self.repo,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            &raw,
        )
        .unwrap();
        adlc_conformance::test_env::git_in(&self.repo, &["update-ref", reference, signed.trim()])
            .unwrap();
    }
}
