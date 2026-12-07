use crate::support;
use adlc_evidence::*;
use adlc_gate::*;
use serde_json::{Value, json};
use support::{
    Host, ID,
    repo::{Repo, git, git_bytes},
    subject,
};

const STEPS: &[&str] = &[
    "plan-approval",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];
const SPEC: &str = "# Synthetic change\n\n## Intent\nUpdate configuration.\n\n## Done when\n1. The configuration is updated.\n\n## Behavior choices\n- No new test: The configuration is checked by the existing checks.\n\n## Out of scope\n- Other changes.\n\n## Known gaps\nNone.\n\n---\n\n## Appendix\n\n### Checks\nCheck 1: `git status`\n";

struct NoComments;
impl Comments for NoComments {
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
}

struct Fixture {
    repo: Repo,
    base: String,
    recorded: String,
    proof: String,
    head: String,
    ticket: Value,
}
impl Fixture {
    fn new() -> Self {
        Self::with_ticket_first(false)
    }
    fn with_ticket_first(ticket_first: bool) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(format!(".adlc/changes/{ID}"))).unwrap();
        let base = repo.commit(
            ".adlc/config.json",
            r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
        );
        let recorded = repo.commit(".gitignore", "cache/\n");
        let patch = subject(&repo.0, &recorded, Some(&base))
            .unwrap()
            .patch_id
            .unwrap();
        let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic change","request":{"text":"Update configuration","source":{"kind":"existing-work","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"},{"id":"existing-work","from":"diff","reason":"Existing commits"}],"steps":STEPS,"size":"standard","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}},"existingWork":{"base":base,"baseRef":"refs/remotes/origin/HEAD","head":recorded,"patchId":patch,"commitCount":1,"commits":[{"sha":recorded,"subject":"Synthetic change"}],"owner":{"kind":"runner","reason":"no-open-pull-request","head":recorded,"readAt":"2026-11-12T00:00:00Z"},"intent":{"source":"commits"}}});
        adlc_ticket::ticket::from_bytes(&serde_json::to_vec(&ticket).unwrap(), ID).unwrap();
        let spec_path = format!(".adlc/changes/{ID}/spec.md");
        let ticket_path = format!(".adlc/changes/{ID}/ticket.json");
        let proof = if ticket_first {
            repo.commit(&ticket_path, &ticket.to_string());
            repo.commit(&spec_path, SPEC)
        } else {
            repo.commit(&spec_path, SPEC);
            repo.commit(&ticket_path, &ticket.to_string())
        };
        Self {
            repo,
            base,
            recorded,
            head: proof.clone(),
            proof,
            ticket,
        }
    }
    fn proof_evidence(&self) -> Value {
        json!({"schema":"adlc.base-proof/1", "base":self.ticket["existingWork"]["base"], "head":self.proof,
            "command":null, "scope":null, "testPaths":[], "testPathCount":0,
            "runA":null, "runB":null, "runC":null, "kind":"config-only-no-test"})
    }
    fn store_proof(&self, value: &Value) -> EvidenceRef {
        let mut evidence = put_evidence(
            &self.repo.0,
            ID,
            EvidenceKind::TestOutput,
            &serde_json::to_vec(value).unwrap(),
        )
        .unwrap();
        evidence.name = "base-proof".into();
        evidence
    }
    /// Signs a chain of `steps`. One read scope covers the chain, as one request of the
    /// core does: each subject is computed once.
    fn chain(
        &self,
        steps: &[&str],
        approved_spec: &str,
        person: bool,
        edit: impl Fn(&mut Statement),
    ) {
        reuse_object_reads(|| self.chain_in_scope(steps, approved_spec, person, edit));
    }
    fn chain_in_scope(
        &self,
        steps: &[&str],
        approved_spec: &str,
        person: bool,
        edit: impl Fn(&mut Statement),
    ) {
        let spec = adlc_ticket::spec::parse(approved_spec).unwrap();
        let approval = adlc_ticket::approval::covered_ticket(&spec, &self.ticket).hash();
        let mut resigner = support::Resigner::new(&self.repo.0);
        for step in steps {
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
                    signals: vec!["behavior-change".into(), "existing-work".into()],
                    reviewers: if *step == "review" {
                        vec![Reviewer {
                            id: "spec-diff".into(),
                            model: "synthetic".into(),
                            confirmed: 0,
                            dismissed: 0,
                            needs_person: 0,
                            follow_ups: 0,
                        }]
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
                    },
                    previous: None,
                    time: "2026-11-12T00:00:00Z".into(),
                },
            };
            if *step == "base-proof" {
                st.predicate
                    .evidence
                    .push(self.store_proof(&self.proof_evidence()));
            }
            if matches!(*step, "base-proof" | "certificate") {
                let mut work = self.ticket["existingWork"].clone();
                work["schema"] = json!("adlc.existing-work/1");
                let mut evidence = put_evidence(
                    &self.repo.0,
                    ID,
                    EvidenceKind::TestOutput,
                    &serde_json::to_vec(&work).unwrap(),
                )
                .unwrap();
                evidence.name = "existing-work".into();
                st.predicate.evidence.push(evidence);
            }
            edit(&mut st);
            let commit = if *step == "plan-approval" && person {
                append_person(&self.repo.0, ID, st, &Signer::Unsigned)
            } else {
                append(&self.repo.0, ID, st, &Signer::Unsigned)
            }
            .unwrap();
            resigner.sign(&commit, &format!("refs/adlc/cert/{ID}"));
        }
    }
    fn report(&self) -> Report {
        verify(
            Input {
                base: &self.base,
                head: &self.head,
                pr: 7,
                mode: Some(Mode::Enforce),
                secret: &Secret::new(String::new()),
            },
            &SafeGit(self.repo.0.clone()),
            &Host("author@example.org"),
            &NoComments,
        )
    }
    fn fail_no_test(&self) {
        let report = self.report();
        assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
        assert!(
            report.text.contains("No changed frozen test at base-proof"),
            "{}",
            report.text
        );
    }
    fn set_spec(&mut self, spec: &str) {
        self.head = self
            .repo
            .commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
        self.proof = self.head.clone();
    }
    fn bind_recorded(&mut self) {
        self.ticket["existingWork"]["base"] = json!(self.base);
        self.ticket["existingWork"]["head"] = json!(self.recorded);
        self.ticket["existingWork"]["owner"]["head"] = json!(self.recorded);
        self.ticket["existingWork"]["patchId"] = json!(
            subject(&self.repo.0, &self.recorded, Some(&self.base))
                .unwrap()
                .patch_id
                .unwrap()
        );
        self.head = self.repo.commit(
            &format!(".adlc/changes/{ID}/ticket.json"),
            &self.ticket.to_string(),
        );
        self.proof = self.head.clone();
    }
}

#[test]
fn approved_config_only_skips_new_test_without_claiming_base_was_tested() {
    let f = Fixture::new();
    f.chain(STEPS, SPEC, true, |_| {});
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report
            .text
            .contains("No new test was required for this approved config-only change; no base-test proof was made."),
        "{}",
        report.text
    );
    assert!(
        !report.text.contains("core proved them against the base"),
        "{}",
        report.text
    );
}

#[test]
fn missing_or_contradictory_proof_evidence_cannot_authorize_skip() {
    let mut cases: Vec<Box<dyn Fn() + Sync>> = vec![
        Box::new(|| {
            let f = Fixture::new();
            f.chain(STEPS, SPEC, true, |st| {
                if st.predicate.step == "base-proof" {
                    st.predicate.evidence.retain(|e| e.name != "base-proof");
                }
            });
            f.fail_no_test();
        }),
        Box::new(|| {
            let f = Fixture::new();
            f.chain(STEPS, SPEC, true, |_| {});
            let reference = format!("refs/adlc/evidence/{}/{ID}", adlc_evidence::shard(ID));
            git(&f.repo.0, &["update-ref", "-d", &reference]);
            f.fail_no_test();
            assert!(
                f.report()
                    .text
                    .contains("restore and publish the run's original evidence ref")
            );
        }),
        Box::new(|| {
            fails_with_proof(|f| {
                let mut proof = f.proof_evidence();
                proof.as_object_mut().unwrap().remove("runA");
                proof
            });
        }),
    ];
    for (field, value) in [
        ("kind", json!("no-tests-required")),
        ("schema", json!("adlc.other/1")),
        ("command", json!("synthetic")),
        ("scope", json!({"paths":[]})),
        ("runA", json!(0)),
        ("runB", json!(1)),
        ("runC", json!({})),
        ("testPaths", json!(["tests/extra.rs"])),
        ("testPathCount", json!(1)),
        ("base", json!("other")),
        ("head", json!("other")),
    ] {
        cases.push(Box::new(move || {
            fails_with_proof(|f| {
                let mut proof = f.proof_evidence();
                proof[field] = value.clone();
                proof
            });
        }));
    }
    // Each case builds its own repository, and almost all of its time is git starts,
    // which cost the most on Windows. So the cases run on a few threads; every case runs.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(case) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    case();
                }
            });
        }
    });
}

/// A run whose `base-proof` statement names the proof that `proof` makes for a new
/// fixture cannot skip the test.
fn fails_with_proof(proof: impl Fn(&Fixture) -> Value) {
    let f = Fixture::new();
    let replacement = f.store_proof(&proof(&f));
    f.chain(STEPS, SPEC, true, |st| {
        if st.predicate.step == "base-proof" {
            *st.predicate
                .evidence
                .iter_mut()
                .find(|e| e.name == "base-proof")
                .unwrap() = replacement.clone();
        }
    });
    f.fail_no_test();
}

#[test]
fn proof_evidence_bytes_must_match_the_signed_digest() {
    let f = Fixture::new();
    f.chain(STEPS, SPEC, true, |_| {});
    let entries = read_chain(&f.repo.0, ID).unwrap();
    let proof = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<Statement>(bytes).unwrap())
        .find(|s| s.predicate.step == "base-proof")
        .unwrap();
    let digest = proof
        .predicate
        .evidence
        .iter()
        .find(|e| e.name == "base-proof")
        .unwrap()
        .digest
        .strip_prefix("sha256:")
        .unwrap();
    let blob = String::from_utf8(git_bytes(
        &f.repo.0,
        &["hash-object", "-w", "--stdin"],
        b"tampered proof\n",
    ))
    .unwrap();
    let subtree = String::from_utf8(git_bytes(
        &f.repo.0,
        &["mktree"],
        format!("100644 blob {}\t{digest}\n", blob.trim()).as_bytes(),
    ))
    .unwrap();
    let tree = String::from_utf8(git_bytes(
        &f.repo.0,
        &["mktree"],
        format!("040000 tree {}\tsha256\n", subtree.trim()).as_bytes(),
    ))
    .unwrap();
    let commit = git(
        &f.repo.0,
        &["commit-tree", tree.trim(), "-m", "Synthetic evidence"],
    );
    let reference = format!("refs/adlc/evidence/{}/{ID}", adlc_evidence::shard(ID));
    git(&f.repo.0, &["update-ref", &reference, &commit]);
    f.fail_no_test();
}

#[test]
fn reason_must_be_nonempty_in_the_approved_human_behavior_choices() {
    for spec in [
        SPEC.replace(
            "- No new test: The configuration is checked by the existing checks.\n",
            "",
        ),
        SPEC.replace(
            "- No new test: The configuration is checked by the existing checks.",
            "- No new test:  ",
        ),
        SPEC.replace(
            "- No new test: The configuration is checked by the existing checks.\n",
            "",
        )
        .replace(
            "### Checks\n",
            "### Checks\n- No new test: Existing checks.\n",
        ),
    ] {
        let mut f = Fixture::new();
        f.set_spec(&spec);
        f.chain(STEPS, &spec, true, |_| {});
        f.fail_no_test();
    }
}

#[test]
fn stale_or_nonperson_approval_cannot_authorize_skip() {
    let mut f = Fixture::new();
    f.set_spec(&SPEC.replace("existing checks", "new checks"));
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
    assert!(f.report().text.contains("Plan approval does not cover"));

    let f = Fixture::new();
    f.chain(STEPS, SPEC, false, |_| {});
    f.fail_no_test();
}

#[test]
fn a_reason_added_after_proof_cannot_authorize_it() {
    let mut f = Fixture::new();
    let without_reason = SPEC.replace(
        "- No new test: The configuration is checked by the existing checks.\n",
        "",
    );
    f.set_spec(&without_reason);
    let proof = f.proof.clone();
    f.set_spec(SPEC);
    f.proof = proof;
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
}

#[test]
fn rebase_cannot_add_a_reason_missing_at_the_original_proof() {
    let mut f = Fixture::new();
    let without_reason = SPEC.replace(
        "- No new test: The configuration is checked by the existing checks.\n",
        "",
    );
    f.set_spec(&without_reason);
    let proof = f.proof.clone();
    f.set_spec(SPEC);
    f.proof = proof;
    f.chain(STEPS, SPEC, true, |_| {});
    let old_base = f.base.clone();
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "upstream", &old_base],
    );
    f.base = f.repo.commit("upstream.rs", "fn unrelated() {}\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &["rebase", "--quiet", "--onto", &f.base, &old_base],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    f.fail_no_test();
}

#[test]
fn mixed_full_or_proof_diff_cannot_authorize_skip() {
    let mut f = Fixture::new();
    f.head = f.repo.commit("source.rs", "fn change() {}\n");
    f.proof = f.head.clone();
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();

    let mut f = Fixture::new();
    f.proof = f.repo.commit("source.rs", "fn temporary() {}\n");
    git(&f.repo.0, &["rm", "--quiet", "source.rs"]);
    git(
        &f.repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Remove temporary source",
        ],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
}

#[test]
fn config_changes_after_the_recorded_head_cannot_use_the_exemption() {
    let mut f = Fixture::new();
    f.head = f.repo.commit(".gitignore", "cache/\nother/\n");
    f.proof = f.head.clone();
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
}

#[test]
fn reverted_config_changes_after_the_recorded_head_cannot_use_the_exemption() {
    let mut f = Fixture::new();
    f.repo.commit(".gitignore", "cache/\nother/\n");
    f.head = f.repo.commit(".gitignore", "cache/\n");
    f.proof = f.head.clone();
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
}

fn side_branch_before_recorded(f: &Fixture) {
    // This side branch forks before the recorded config change.
    git(&f.repo.0, &["checkout", "--quiet", "-b", "side", &f.base]);
}

fn merge_side(f: &mut Fixture) {
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "--no-gpg-sign",
            "-m",
            "Merge side",
            "side",
        ],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    f.proof = f.head.clone();
}

#[test]
fn reverted_non_metadata_on_a_merged_side_branch_cannot_use_the_exemption() {
    let mut f = Fixture::new();
    side_branch_before_recorded(&f);
    f.repo.commit("side.rs", "fn temporary() {}\n");
    git(&f.repo.0, &["rm", "--quiet", "side.rs"]);
    git(
        &f.repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Remove side work",
        ],
    );
    merge_side(&mut f);
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
}

#[test]
fn merged_side_branch_with_only_run_metadata_still_qualifies() {
    let mut f = Fixture::new();
    side_branch_before_recorded(&f);
    std::fs::create_dir_all(f.repo.0.join(format!(".adlc/changes/{ID}"))).unwrap();
    f.repo
        .commit(&format!(".adlc/changes/{ID}/questions.json"), "{}\n");
    merge_side(&mut f);
    f.chain(STEPS, SPEC, true, |_| {});
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("no base-test proof was made"),
        "{}",
        report.text
    );
}

#[test]
fn config_only_exemption_uses_merge_base_when_target_advances() {
    let mut f = Fixture::new();
    f.chain(STEPS, SPEC, true, |_| {});
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "upstream", &f.base],
    );
    f.base = f.repo.commit("upstream.rs", "fn unrelated() {}\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("no base-test proof was made"),
        "{}",
        report.text
    );
}

#[test]
fn rebased_proof_anchors_to_approved_spec_after_ticket() {
    let mut f = Fixture::with_ticket_first(true);
    f.chain(STEPS, SPEC, true, |_| {});
    let old_base = f.base.clone();
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "upstream", &old_base],
    );
    f.base = f.repo.commit("upstream.rs", "fn unrelated() {}\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &["rebase", "--quiet", "--onto", &f.base, &old_base],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("no base-test proof was made"),
        "{}",
        report.text
    );
}

#[test]
fn approved_config_only_exemption_survives_a_clean_rebase() {
    let mut f = Fixture::new();
    f.chain(STEPS, SPEC, true, |_| {});
    let old_base = f.base.clone();
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "upstream", &old_base],
    );
    f.base = f
        .repo
        .commit("upstream.md", "Independent upstream change\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &["rebase", "--quiet", "--onto", &f.base, &old_base],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("no base-test proof was made"),
        "{}",
        report.text
    );
}

fn staged_config(repo: &Repo, mode: &str, content: &str) -> String {
    let blob = String::from_utf8(git_bytes(
        &repo.0,
        &["hash-object", "-w", "--stdin"],
        content.as_bytes(),
    ))
    .unwrap();
    git(
        &repo.0,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("{mode},{},biome.json", blob.trim()),
        ],
    );
    git(
        &repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Update synthetic config",
        ],
    );
    git(&repo.0, &["rev-parse", "HEAD"])
}

#[test]
fn executable_symlink_and_mode_changes_never_qualify() {
    for (before, after) in [
        ("100755", "100755"),
        ("120000", "120000"),
        ("100644", "100755"),
    ] {
        let mut f = Fixture::new();
        f.base = staged_config(&f.repo, before, "before\n");
        f.recorded = staged_config(&f.repo, after, "after\n");
        f.bind_recorded();
        f.chain(STEPS, SPEC, true, |_| {});
        f.fail_no_test();
    }
}

#[test]
fn request_tests_cannot_be_hidden_by_canceling_a_prior_deletion() {
    let mut f = Fixture::new();
    std::fs::create_dir_all(f.repo.0.join("tests")).unwrap();
    f.base = f
        .repo
        .commit("tests/behavior.rs", "#[test] fn existing() {}\n");
    f.repo.commit(".gitignore", "cache/\nother/\n");
    git(&f.repo.0, &["rm", "--quiet", "tests/behavior.rs"]);
    git(
        &f.repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Remove synthetic test",
        ],
    );
    f.recorded = git(&f.repo.0, &["rev-parse", "HEAD"]);
    std::fs::create_dir_all(f.repo.0.join("tests")).unwrap();
    f.repo
        .commit("tests/behavior.rs", "#[test] fn existing() {}\n");
    f.ticket["existingWork"]["intent"]["source"] = json!("request");
    f.bind_recorded();
    f.chain(STEPS, SPEC, true, |_| {});
    f.fail_no_test();
}

#[test]
fn exemption_keeps_mutation_review_and_frozen_config() {
    let f = Fixture::new();
    let steps: Vec<_> = STEPS
        .iter()
        .copied()
        .filter(|step| *step != "mutation")
        .collect();
    f.chain(&steps, SPEC, true, |st| {
        if st.predicate.step == "review" {
            st.predicate.reviewers.clear();
        }
    });
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("mutation"), "{}", report.text);
    assert!(report.text.contains("spec-diff"), "{}", report.text);

    let mut f = Fixture::new();
    f.head = f.repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"other":true}"#,
    );
    f.chain(STEPS, SPEC, true, |_| {});
    assert!(
        f.report()
            .text
            .contains("Changed frozen file `.adlc/config.json`")
    );

    let mut f = Fixture::new();
    f.ticket["title"] = json!("Updated synthetic title");
    f.head = f.repo.commit(
        &format!(".adlc/changes/{ID}/ticket.json"),
        &f.ticket.to_string(),
    );
    f.chain(STEPS, SPEC, true, |_| {});
    assert!(f.report().text.contains(&format!(
        "Changed frozen file `.adlc/changes/{ID}/ticket.json`"
    )));
}
