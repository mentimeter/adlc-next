use crate::support;
use adlc_evidence::*;
use adlc_gate::*;
use serde_json::{Value, json};
use support::{
    Host, ID,
    repo::{Repo, git},
    subject,
};

pub(crate) const STEPS: &[&str] = &[
    "plan-approval",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];
const SPEC: &str = "# Synthetic change\n\n## Intent\nMake the answer available.\n\n## Done when\n1. The answer is available.\n\n## Behavior choices\nReturn a number.\n\n## Out of scope\n- Other answers.\n\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---\n\n## Appendix\n\n### Checks\nCheck 1: `cargo test`\n";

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

/// The host's author of the pull request. `None` is a host that cannot report it.
struct AuthorHost(Option<bots::Account>);
impl Comments for AuthorHost {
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
        let author = self.0.clone().ok_or_else(|| Error {
            message: "Synthetic host without the author.".into(),
            next: "Synthetic.".into(),
        })?;
        Ok(bots::PullRequest {
            author,
            head: String::new(),
            commits: vec![],
        })
    }
}

pub(crate) struct Fixture {
    pub(crate) repo: Repo,
    pub(crate) base: String,
    pub(crate) recorded: String,
    pub(crate) proof: String,
    pub(crate) head: String,
    pub(crate) ticket: Value,
    /// The approver of a policy plan approval; `None` signs a person's approval.
    pub(crate) approver: Option<Approver>,
}
impl Fixture {
    pub(crate) fn new() -> Self {
        Self::with_config(r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#)
    }
    fn with_config(config: &str) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(format!(".adlc/changes/{ID}"))).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        let base = repo.commit(".adlc/config.json", config);
        repo.commit(
            "tests/behavior.rs",
            "#[test] fn answer() { assert_eq!(42, 42); }\n",
        );
        let recorded = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
        let patch = subject(&repo.0, &recorded, Some(&base))
            .unwrap()
            .patch_id
            .unwrap();
        let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic change","request":{"text":"Check existing behavior","source":{"kind":"retroactive","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"},{"id":"retroactive","from":"diff","reason":"Existing commits"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}},"retroactive":{"base":base,"baseRef":"refs/remotes/origin/HEAD","head":recorded,"patchId":patch,"commitCount":999,"commits":[{"sha":recorded,"subject":"Forged subject must not appear"}],"owner":{"kind":"runner","reason":"no-open-pull-request"},"intent":{"source":"commits"}}});
        let mut ticket = ticket;
        ticket["retroactive"]["owner"]["head"] = json!(recorded);
        ticket["retroactive"]["owner"]["readAt"] = json!("2026-11-12T00:00:00Z");
        adlc_ticket::ticket::from_bytes(&serde_json::to_vec(&ticket).unwrap(), ID).unwrap();
        repo.commit(&format!(".adlc/changes/{ID}/spec.md"), SPEC);
        let proof = repo.commit(
            &format!(".adlc/changes/{ID}/ticket.json"),
            &ticket.to_string(),
        );
        Self {
            repo,
            base,
            recorded,
            head: proof.clone(),
            proof,
            ticket,
            approver: None,
        }
    }
    pub(crate) fn save(&mut self) {
        self.head = self.repo.commit(
            &format!(".adlc/changes/{ID}/ticket.json"),
            &self.ticket.to_string(),
        );
        self.proof = self.head.clone();
    }
    pub(crate) fn chain(&self, steps: &[&str], edit: impl Fn(&mut Statement)) {
        let spec = adlc_ticket::spec::parse(SPEC).unwrap();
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
                    signals: vec!["behavior-change".into(), "retroactive".into()],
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
                        build: None,
                    },
                    previous: None,
                    time: "2026-11-12T00:00:00Z".into(),
                },
            };
            if matches!(*step, "base-proof" | "certificate")
                && self.ticket.get("retroactive").is_some()
            {
                let mut work = self.ticket["retroactive"].clone();
                work["schema"] = json!("adlc.retroactive/1");
                let mut evidence = put_evidence(
                    &self.repo.0,
                    ID,
                    EvidenceKind::TestOutput,
                    &serde_json::to_vec(&work).unwrap(),
                )
                .unwrap();
                evidence.name = "retroactive".into();
                st.predicate.evidence.push(evidence);
            }
            edit(&mut st);
            let commit = if *step == "plan-approval" {
                match self.approver {
                    Some(approver) => {
                        append_policy(&self.repo.0, ID, st, &Signer::Unsigned, approver)
                    }
                    None => append_person(&self.repo.0, ID, st, &Signer::Unsigned),
                }
            } else {
                append(&self.repo.0, ID, st, &Signer::Unsigned)
            }
            .unwrap();
            // Only the fake host checks this synthetic signature.
            resigner.sign(&commit, &format!("refs/adlc/cert/{ID}"));
        }
    }
    pub(crate) fn report(&self) -> Report {
        self.report_with(&NoComments)
    }
    fn report_with(&self, comments: &dyn Comments) -> Report {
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
            comments,
        )
    }
    fn fails(&self, finding: &str) {
        let report = self.report();
        assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
        assert!(report.text.contains(finding), "{}", report.text);
        assert!(
            !report.text.contains("Tests were not written first"),
            "{}",
            report.text
        );
    }
}

#[test]
fn usage_entry_does_not_change_retroactive_gate() {
    let f = Fixture::new();
    let mut usage = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        br#"{"schema":"adlc.usage/1","usage":"unknown","reason":"synthetic"}"#,
    )
    .unwrap();
    usage.name = "usage".into();
    f.chain(STEPS, |st| {
        if st.predicate.step == "certificate" {
            st.predicate.evidence.push(usage.clone());
        }
    });
    check_chain(&f.repo.0, ID, &Verify::Unsigned).unwrap();
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn retroactive_chain_passes() {
    let f = Fixture::new();
    f.chain(STEPS, |_| {});
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text
            .contains("Owner: the person who ran it (no open pull request when the run started).")
    );
    assert!(r.text.contains("Intent: from the commit messages."));
}

/// A `flaky-test` evidence entry on a passing `base-proof` statement is accepted only with
/// its matching record (contract §10, "Flaky passes").
#[test]
fn base_proof_flaky_evidence_needs_a_matching_record() {
    for (case, record_step, other_tree, missing, expected) in [
        ("matching", "base-proof", false, false, None),
        (
            "missing record",
            "base-proof",
            false,
            true,
            Some(
                "records a flaky pass, but its flaky-test evidence is missing or does not match the statement",
            ),
        ),
        (
            "another step",
            "build",
            false,
            false,
            Some("names another step or tree than its statement"),
        ),
        (
            "another tree",
            "base-proof",
            true,
            false,
            Some("names another step or tree than its statement"),
        ),
    ] {
        let f = Fixture::new();
        let tree = subject(&f.repo.0, &f.proof, Some(&f.base))
            .unwrap()
            .git_tree;
        let evidence = if missing {
            EvidenceRef {
                name: FLAKY_EVIDENCE.into(),
                digest: format!("sha256:{}", "0".repeat(64)),
            }
        } else {
            let record = FlakyEvidence {
                schema: FLAKY_SCHEMA.into(),
                step: record_step.into(),
                tree: if other_tree {
                    "0".repeat(40)
                } else {
                    tree.clone()
                },
                reruns: vec![FlakyRerun {
                    command: "cargo test --offline".into(),
                    exit: 101,
                    failed: vec!["slow".into()],
                    rerun: "cargo test --offline -- --exact slow && cargo test --offline -- --test-threads=2".into(),
                    first_log: "test slow ... FAILED".into(),
                    rerun_log: "test slow ... ok".into(),
                }],
            };
            let mut entry = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                &serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            entry.name = FLAKY_EVIDENCE.into();
            entry
        };
        f.chain(STEPS, |statement| {
            if statement.predicate.step == "base-proof" {
                statement.predicate.evidence.push(evidence.clone());
            }
        });
        let report = f.report();
        let line = "Flaky pass at base-proof: `slow` failed in `cargo test --offline`, then passed on one rerun of only the failed test files (`cargo test --offline -- --exact slow && cargo test --offline -- --test-threads=2`). It spent no try.";
        match expected {
            None => {
                assert_eq!(report.verdict, Verdict::Pass, "{case}: {}", report.text);
                assert!(report.text.contains(line), "{case}: {}", report.text);
            }
            Some(finding) => {
                assert_eq!(report.verdict, Verdict::Fail, "{case}: {}", report.text);
                assert!(report.text.contains(finding), "{case}: {}", report.text);
                assert!(!report.text.contains(line), "{case}: {}", report.text);
            }
        }
    }
}

fn spec_without_section(f: &mut Fixture, section: &str) {
    let spec = SPEC.replace(&format!("## {section}\nNone.\n\n"), "");

    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &spec);
    f.proof = f.head.clone();
    let digest =
        adlc_ticket::approval::covered_ticket(&adlc_ticket::spec::parse(&spec).unwrap(), &f.ticket)
            .hash();
    f.chain(STEPS, |st| {
        if st.predicate.step == "plan-approval" {
            st.predicate.evidence[0].digest = digest.clone();
        }
    });
}

#[test]
fn request_intent_chain_requires_known_gaps() {
    for (section, message) in [
        ("Known gaps", "needs a `## Known gaps` section"),
        ("Quality repairs", "needs a `## Quality repairs` section"),
    ] {
        let mut f = Fixture::new();
        f.ticket["retroactive"]["intent"]["source"] = json!("request");
        f.save();
        spec_without_section(&mut f, section);
        f.fails(message);
    }
}

#[test]
fn older_retroactive_chain_without_known_gaps_still_passes() {
    for section in ["Known gaps", "Quality repairs"] {
        let mut f = Fixture::new();
        spec_without_section(&mut f, section);
        let report = f.report();
        assert_eq!(report.verdict, Verdict::Pass, "{section}: {}", report.text);
    }
}

#[test]
fn chain_without_retroactive_signal_refuses_known_gaps() {
    for (remove, message) in [
        (
            "Quality repairs",
            "`## Known gaps` is only for a retroactive run",
        ),
        (
            "Known gaps",
            "`## Quality repairs` is only for a retroactive run",
        ),
    ] {
        let mut f = Fixture::new();
        f.ticket.as_object_mut().unwrap().remove("retroactive");
        f.ticket["signals"]
            .as_array_mut()
            .unwrap()
            .retain(|s| s["id"] != "retroactive");
        f.ticket["request"]["source"]["kind"] = json!("chat");
        let steps: Vec<_> = STEPS
            .iter()
            .map(|s| if *s == "base-proof" { "test-first" } else { *s })
            .collect();
        f.ticket["steps"] = json!(steps);
        f.save();
        let spec = SPEC.replace(&format!("## {remove}\nNone.\n\n"), "");
        f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &spec);
        f.proof = f.head.clone();
        let digest = adlc_ticket::approval::covered_ticket(
            &adlc_ticket::spec::parse(&spec).unwrap(),
            &f.ticket,
        )
        .hash();
        f.chain(&steps, |st| {
            st.predicate.signals.retain(|s| s != "retroactive");
            if st.predicate.step == "plan-approval" {
                st.predicate.evidence[0].digest = digest.clone();
            }
        });
        f.fails(message);
    }
}

#[test]
fn retroactive_approval_digest_covers_known_gaps() {
    let mut f = Fixture::new();
    let spec = SPEC.replacen("None.", "Scheduled answers are not built in this run.", 1);
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &spec);
    let digest =
        adlc_ticket::approval::covered_ticket(&adlc_ticket::spec::parse(&spec).unwrap(), &f.ticket)
            .hash();
    f.chain(STEPS, |st| {
        if st.predicate.step == "plan-approval" {
            st.predicate.evidence[0].digest = digest.clone();
        }
    });
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    f.head = f.repo.commit(
        &format!(".adlc/changes/{ID}/spec.md"),
        &spec.replace("Scheduled answers are not built in this run.", "None."),
    );
    f.fails("Plan approval does not cover");
}

#[test]
fn approved_spec_with_hidden_characters_fails() {
    let mut f = Fixture::new();
    // A bidirectional override, built at run time, in the covered intent.
    let spec = SPEC.replace(
        "Make the answer available.",
        &format!(
            "Make the {}answer available.",
            char::from_u32(0x202E).unwrap()
        ),
    );
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &spec);
    f.proof = f.head.clone();
    let digest =
        adlc_ticket::approval::covered_ticket(&adlc_ticket::spec::parse(&spec).unwrap(), &f.ticket)
            .hash();
    f.chain(STEPS, |st| {
        if st.predicate.step == "plan-approval" {
            st.predicate.evidence[0].digest = digest.clone();
        }
    });
    f.fails("spec.md: Line 4 above the --- line holds U+202E");
}

#[test]
fn status_comment_says_intent_from_the_request() {
    let mut f = Fixture::new();
    f.ticket["retroactive"]["intent"]["source"] = json!("request");
    f.save();
    f.chain(STEPS, |_| {});
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Intent: from the request."),
        "{}",
        report.text
    );
}

#[test]
fn retroactive_needs_base_proof_not_test_first() {
    for replacement in [false, true] {
        let mut f = Fixture::new();
        let mut steps: Vec<_> = STEPS
            .iter()
            .copied()
            .filter(|s| *s != "base-proof")
            .collect();
        if replacement {
            steps.insert(1, "test-first");
        }
        f.ticket["steps"] = json!(steps);
        f.save();
        f.chain(&steps, |_| {});
        f.fails("base-proof");
        if replacement {
            f.fails("test-first");
        }
    }
    let f = Fixture::new();
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain(&steps, |_| {});
    f.fails("test-first");
}

#[test]
fn retroactive_signal_dropped_from_ticket_still_requires_base_proof() {
    let mut f = Fixture::new();
    f.ticket.as_object_mut().unwrap().remove("retroactive");
    f.ticket["signals"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["id"] != "retroactive");
    let steps: Vec<_> = STEPS
        .iter()
        .copied()
        .filter(|s| *s != "base-proof")
        .collect();
    f.ticket["steps"] = json!(steps);
    f.save();
    f.chain(&steps, |_| {});
    f.fails("base-proof");
}

#[test]
fn edited_ticket_base_is_refused() {
    let mut f = Fixture::new();
    f.ticket["retroactive"]["base"] = json!(f.recorded);
    f.save();
    f.chain(STEPS, |_| {});
    f.fails("The retroactive run's base");
}

#[test]
fn forged_local_base_fails_patch_id() {
    let f = Fixture::new();
    f.chain(STEPS, |st| {
        if st.predicate.step == "base-proof" {
            st.subject[0].digest = subject(&f.repo.0, &f.proof, Some(&f.recorded)).unwrap();
        }
    });
    f.fails("patch id for `base-proof`");
}

#[test]
fn recorded_head_outside_pull_request_is_refused() {
    let mut f = Fixture::new();
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "outside", &f.base],
    );
    let outside = f.repo.commit("outside.rs", "fn unrelated() {}\n");
    let patch = subject(&f.repo.0, &outside, Some(&f.base))
        .unwrap()
        .patch_id
        .unwrap();
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    f.ticket["retroactive"]["head"] = json!(outside);
    f.ticket["retroactive"]["patchId"] = json!(patch);
    f.save();
    f.chain(STEPS, |_| {});
    f.fails("recorded head");
}

#[test]
fn retroactive_requires_spec_diff_review() {
    let f = Fixture::new();
    f.chain(STEPS, |st| st.predicate.reviewers.clear());
    f.fails("spec-diff");
}

#[test]
fn rebased_retroactive_with_pruned_original_objects_passes() {
    let mut f = Fixture::new();
    f.chain(STEPS, |_| {});
    let old = f.base.clone();
    git(&f.repo.0, &["checkout", "--quiet", "-b", "upstream", &old]);
    f.base = f
        .repo
        .commit("upstream.md", "Independent upstream change\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(&f.repo.0, &["rebase", "--quiet", "--onto", &f.base, &old]);
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    git(&f.repo.0, &["reflog", "expire", "--expire=now", "--all"]);
    git(&f.repo.0, &["prune", "--expire=now"]);
    assert!(
        !support::repo::output(&f.repo.0, &["cat-file", "-e", &f.recorded], &[])
            .status
            .success()
    );
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn metadata_retroactive_does_not_need_a_frozen_test() {
    let mut f = Fixture::new();
    // The trusted base already has the tests and implementation. Only metadata
    // and this run's plan follow it.
    f.base = f.recorded.clone();
    f.recorded = f.repo.commit("guide.md", "Synthetic usage guide\n");
    f.ticket["retroactive"]["base"] = json!(f.base);
    f.ticket["retroactive"]["head"] = json!(f.recorded);
    f.ticket["retroactive"]["patchId"] = json!(
        subject(&f.repo.0, &f.recorded, Some(&f.base))
            .unwrap()
            .patch_id
            .unwrap()
    );
    f.ticket["signals"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["id"] != "behavior-change");
    f.ticket["tests"]["required"] = json!(false);
    let steps: Vec<_> = STEPS.iter().copied().filter(|s| *s != "mutation").collect();
    f.ticket["steps"] = json!(steps);
    f.save();
    f.chain(&steps, |st| {
        st.predicate.signals.retain(|s| s != "behavior-change")
    });
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn retroactive_comment_caps_and_escapes_derived_commits() {
    let mut f = Fixture::new();
    for n in 0..23 {
        f.repo
            .commit("guide.md", &format!("Synthetic guide revision {n}\n"));
        git(
            &f.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "--amend",
                "-m",
                "Synthetic `subject` @everyone",
            ],
        );
    }
    f.recorded = git(&f.repo.0, &["rev-parse", "HEAD"]);
    f.ticket["retroactive"]["head"] = json!(f.recorded);
    f.ticket["retroactive"]["patchId"] = json!(
        subject(&f.repo.0, &f.recorded, Some(&f.base))
            .unwrap()
            .patch_id
            .unwrap()
    );
    f.ticket["retroactive"]["intent"]["source"] = json!("answer");
    f.ticket["retroactive"]["intent"]["decision"] = json!("D1");
    f.save();
    f.chain(STEPS, |_| {});
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    let count: usize = git(
        &f.repo.0,
        &[
            "rev-list",
            "--count",
            &format!("{}..{}", f.base, f.recorded),
        ],
    )
    .parse()
    .unwrap();
    assert!(
        r.text.contains(&format!("+{} more", count - 20)),
        "{}",
        r.text
    );
    assert_eq!(
        r.text.lines().filter(|line| line.starts_with("- ")).count(),
        20
    );
    assert!(
        r.text.contains("`Synthetic 'subject' ＠everyone`"),
        "{}",
        r.text
    );
    assert!(!r.text.contains("@everyone"));
    assert!(r.text.contains("Intent: from the owner's answer."));
}

#[test]
fn rebased_retroactive_passes_by_patch_id() {
    let mut f = Fixture::new();
    f.chain(STEPS, |_| {});
    let old = f.base.clone();
    git(&f.repo.0, &["checkout", "--quiet", "-b", "upstream", &old]);
    f.base = f
        .repo
        .commit("upstream.md", "Independent upstream change\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(&f.repo.0, &["rebase", "--quiet", "--onto", &f.base, &old]);
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn test_edited_after_base_proof_shows_in_the_comment() {
    let mut f = Fixture::new();
    f.head = f
        .repo
        .commit("tests/behavior.rs", "#[test] fn answer() {}\n");
    f.chain(STEPS, |_| {});
    let r = f.report();
    assert!(
        r.text
            .contains("Tests changed after test-first: `tests/behavior.rs`."),
        "{}",
        r.text
    );
    let blob = git(
        &f.repo.0,
        &["rev-parse", &format!("{}:tests/behavior.rs", f.recorded)],
    );
    assert!(
        r.text
            .contains("Tests changed after the recorded head: `tests/behavior.rs`.")
            && r.text.contains(&format!("`{blob}`")),
        "{}",
        r.text
    );
}

#[test]
fn transient_test_edit_after_base_proof_shows_in_the_comment() {
    let mut f = Fixture::new();
    f.repo
        .commit("tests/behavior.rs", "#[test] fn answer() {}\n");
    f.head = f.repo.commit(
        "tests/behavior.rs",
        "#[test] fn answer() { assert_eq!(42, 42); }\n",
    );
    f.chain(STEPS, |_| {});
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text
            .contains("Tests changed after test-first: `tests/behavior.rs`."),
        "{}",
        r.text
    );
}

#[test]
fn retroactive_summary_is_in_the_json_report_only_after_success() {
    let mut f = Fixture::new();
    f.chain(STEPS, |_| {});
    let report = serde_json::to_value(f.report()).unwrap();
    assert_eq!(report["retroactive"]["base"], f.base);
    assert_eq!(report["retroactive"]["head"], f.recorded);
    assert_eq!(report["retroactive"]["commitCount"], 2);
    assert_eq!(
        report["retroactive"]["commits"].as_array().unwrap().len(),
        2
    );
    assert!(
        report["retroactive"]["owner"]
            .as_str()
            .unwrap()
            .contains("the person who ran it")
    );
    assert_eq!(report["retroactive"]["intent"], "the commit messages");
    f.head = f
        .repo
        .commit("tests/behavior.rs", "#[test] fn answer() {}\n");
    let report = serde_json::to_value(f.report()).unwrap();
    assert_eq!(report["verdict"], "Fail");
    assert!(report["retroactive"].is_null());
}

#[test]
fn retroactive_approval_covers_the_recorded_binding() {
    let mut f = Fixture::new();
    let spec = adlc_ticket::spec::parse(SPEC).unwrap();
    let original = adlc_ticket::approval::covered_ticket(&spec, &f.ticket).hash();
    f.ticket["retroactive"]["intent"]["source"] = json!("pull-request");
    f.save();
    f.chain(STEPS, |st| {
        if st.predicate.step == "plan-approval" {
            st.predicate.evidence[0].digest = original.clone();
        }
    });
    f.fails("Plan approval does not cover");
}

#[test]
fn behavior_change_needs_a_frozen_test_at_base_proof() {
    let mut f = Fixture::new();
    git(&f.repo.0, &["rm", "--quiet", "tests/behavior.rs"]);
    git(
        &f.repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Remove synthetic tests",
        ],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    f.proof = f.head.clone();
    f.chain(STEPS, |_| {});
    f.fails("No changed test at base-proof");
}

#[test]
fn missing_person_plan_approval_names_the_required_step() {
    let f = Fixture::new();
    let steps: Vec<_> = STEPS
        .iter()
        .copied()
        .filter(|s| *s != "plan-approval")
        .collect();
    f.chain(&steps, |_| {});
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains(
            "Missing passing `plan-approval` statement; run this step and publish its certificate."
        ),
        "{}",
        report.text
    );
    assert!(
        !report.text.contains("Plan approval does not cover"),
        "{}",
        report.text
    );
}

#[test]
fn owner_kind_changes_no_required_step() {
    for approvers in [false, true] {
        let mut f = Fixture::new();
        if approvers {
            f.ticket["retroactive"]["owner"] = approver_owner(&f.recorded);
        } else {
            f.ticket["retroactive"]["owner"]["reason"] = json!("no-token");
        }
        f.save();
        let steps: Vec<_> = STEPS
            .iter()
            .copied()
            .filter(|s| *s != "plan-approval")
            .collect();
        f.chain(&steps, |_| {});
        f.fails("plan-approval");
    }
}

#[test]
fn status_comment_names_base_commits_owner_and_no_test_first() {
    let mut f = Fixture::new();
    f.ticket["retroactive"]["owner"] = approver_owner(&f.recorded);
    f.ticket["retroactive"]["intent"]["source"] = json!("pull-request");
    f.save();
    f.chain(STEPS, |_| {});
    let r = f.report();
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains(&format!(
            "Retroactive run: 2 commits on base {}, up to {}.",
            &f.base[..12],
            &f.recorded[..12]
        )),
        "{}",
        r.text
    );
    assert!(
        r.text
            .contains(&format!("- {} `test change`", &f.recorded[..7])),
        "{}",
        r.text
    );
    assert!(r.text.contains(&format!("Owner: approved on GitHub by `synthetic-user` at {}, pull request #7 (recorded by the run, not checked).",&f.recorded[..12])),"{}",r.text);
    assert!(
        r.text
            .contains("Intent: from the pull request description.")
    );
    assert!(
        r.text.contains(
            "Tests were not written first. ADLC proved them against the base (base-proof)."
        )
    );
    assert!(!r.text.contains("INJECT"));
    assert!(!r.text.contains("Forged subject"));
}

fn approver_owner(head: &str) -> Value {
    json!({"kind":"pr-approvers","head":head,"readAt":"2026-11-12T00:00:00Z","pullRequest":{"number":7,"url":"https://github.com/example/synthetic/pull/7","headSha":head,"draft":false},"approvers":[{"login":"synthetic-user","reviewId":1,"commit":head}],"approverCount":1,"staleApprovers":[],"staleApproverCount":0,"changesRequested":[],"changesRequestedCount":0})
}

#[test]
fn invalid_owner_login_is_refused() {
    let mut f = Fixture::new();
    f.ticket["retroactive"]["owner"] = approver_owner(&f.recorded);
    f.ticket["retroactive"]["owner"]["approvers"][0]["login"] = json!("@everyone`\nINJECT");
    f.save();
    f.chain(STEPS, |_| {});
    f.fails("Invalid ticket.json");
}

#[test]
fn ticket_base_edited_after_certification_is_bound_to_retroactive_evidence() {
    let mut f = Fixture::new();
    let mut original = f.ticket["retroactive"].clone();
    original["schema"] = json!("adlc.retroactive/1");
    let digest = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        &serde_json::to_vec(&original).unwrap(),
    )
    .unwrap()
    .digest;
    f.ticket["retroactive"]["base"] = json!(f.recorded);
    f.save();
    f.chain(STEPS, |st| {
        for evidence in &mut st.predicate.evidence {
            if evidence.name == "retroactive" {
                evidence.digest = digest.clone();
            }
        }
    });
    f.fails("retroactive");
}

#[test]
fn certificate_retroactive_evidence_must_match_the_ticket() {
    let f = Fixture::new();
    f.chain(STEPS, |st| {
        if st.predicate.step == "certificate" {
            st.predicate
                .evidence
                .iter_mut()
                .find(|e| e.name == "retroactive")
                .unwrap()
                .digest = format!("sha256:{}", "0".repeat(64));
        }
    });
    f.fails("retroactive");
}

#[test]
fn rebased_retroactive_with_pruned_head_requires_base_branch_ancestry() {
    let mut f = Fixture::new();
    let old = f.base.clone();
    git(&f.repo.0, &["checkout", "--quiet", "-b", "unrelated", &old]);
    let unrelated = f.repo.commit("unrelated.md", "Not on the base branch\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    f.ticket["retroactive"]["base"] = json!(unrelated);
    f.save();
    f.chain(STEPS, |_| {});
    git(&f.repo.0, &["checkout", "--quiet", "-b", "upstream", &old]);
    f.base = f
        .repo
        .commit("upstream.md", "Independent upstream change\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(&f.repo.0, &["rebase", "--quiet", "--onto", &f.base, &old]);
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    git(&f.repo.0, &["reflog", "expire", "--expire=now", "--all"]);
    git(&f.repo.0, &["prune", "--expire=now"]);
    assert!(
        !support::repo::output(&f.repo.0, &["cat-file", "-e", &f.recorded], &[])
            .status
            .success()
    );
    f.fails("The retroactive run's base");
}

#[test]
fn the_author_approval_of_retroactive_counts_only_when_the_host_confirms_the_author() {
    const KEPT: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"gates":{"planApproval.retroactive":"person"}}}"#;
    // (config, the author that the run recorded, the host's author and whether it is a bot,
    // the expected finding). No recorded author is a run that started before its pull request.
    type Row<'a> = (
        Option<&'a str>,
        Option<&'a str>,
        Option<(&'a str, bool)>,
        Option<&'a str>,
    );
    let rows: [Row; 6] = [
        (None, Some("writer"), Some(("writer", false)), None),
        (None, None, Some(("writer", false)), None),
        (
            None,
            Some("writer"),
            None,
            Some("the host did not report the pull request author"),
        ),
        (
            None,
            Some("writer"),
            Some(("other", false)),
            Some("the run recorded the author writer, but other opened the pull request"),
        ),
        (
            None,
            None,
            Some(("helper[bot]", true)),
            Some("the pull request author helper[bot] is a bot"),
        ),
        (
            Some(KEPT),
            Some("writer"),
            Some(("writer", false)),
            Some("the trusted base keeps planApproval.retroactive with a person"),
        ),
    ];
    for (config, recorded, host, finding) in rows {
        let mut f = config.map_or_else(Fixture::new, Fixture::with_config);
        f.approver = Some(Approver::Github);
        f.ticket["retroactive"]["owner"] = match recorded {
            Some(login) => {
                json!({"kind":"runner","reason":"no-approval-of-head","head":f.recorded,"readAt":"2026-11-12T00:00:00Z","pullRequest":{"number":7,"url":"https://github.com/example/project/pull/7","headSha":f.recorded,"draft":true,"author":login},"approverCount":0,"staleApprovers":[],"staleApproverCount":0,"changesRequested":[],"changesRequestedCount":0})
            }
            None => {
                json!({"kind":"runner","reason":"head-not-pushed","head":f.recorded,"readAt":"2026-11-12T00:00:00Z"})
            }
        };
        f.save();
        let record = json!({"schema":"adlc.gate-record/1","counts":{"person":0,"policy":1},"decisions":[{"gate":"planApproval.retroactive","question":"approval-0123456789ab","answer":"approve","approver":"github"}]});
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        entry.name = "gate-record".into();
        // A retroactive run is `full`, which needs a person's approval unless its author's
        // approval stands for it.
        let mut size = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            json!({"schema":"adlc.run-size/1","size":"full"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        size.name = "run-size".into();
        f.chain(STEPS, |st| {
            if st.predicate.step == "certificate" {
                st.predicate.evidence.push(entry.clone());
                st.predicate.evidence.push(size.clone());
            }
            if st.predicate.step == "review" {
                let mut security = st.predicate.reviewers[0].clone();
                security.id = "security".into();
                st.predicate.reviewers.push(security);
            }
        });
        let host = host.map(|(login, bot)| bots::Account {
            login: login.into(),
            bot,
        });
        let report = f.report_with(&AuthorHost(host));
        match finding {
            None => {
                assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
                assert!(
                    report.text.contains("The pull request author `writer` approved the plan of this retroactive run automatically."),
                    "{}",
                    report.text
                );
            }
            Some(finding) => {
                assert_ne!(report.verdict, Verdict::Pass, "{finding}: {}", report.text);
                assert!(report.text.contains(finding), "{finding}: {}", report.text);
                assert!(
                    report
                        .text
                        .contains("This size needs a person to approve the plan"),
                    "{finding}: {}",
                    report.text
                );
            }
        }
    }
}

/// A branch test removed after the recorded head needs a record and the `tests` reviewer's
/// confirmation. The gate refuses a removal without either, and lists a confirmed removal.
#[test]
fn removed_branch_test_needs_record_and_tests_confirmation() {
    enum Mode {
        NoRecord,
        Unconfirmed,
        Confirmed,
    }
    let rows = [
        ("no record", Mode::NoRecord, Some("without a record")),
        ("unconfirmed", Mode::Unconfirmed, Some("did not confirm")),
        ("confirmed", Mode::Confirmed, None),
    ];
    for (name, mode, expected) in rows {
        let mut f = Fixture::new();
        f.recorded = f.repo.commit(
            "tests/behavior.rs",
            "#[test]\nfn answer() {}\n#[test]\nfn stays() {}\n",
        );
        f.ticket["retroactive"]["head"] = json!(f.recorded);
        f.ticket["retroactive"]["owner"]["head"] = json!(f.recorded);
        f.ticket["retroactive"]["patchId"] = json!(
            subject(&f.repo.0, &f.recorded, Some(&f.base))
                .unwrap()
                .patch_id
                .unwrap()
        );
        f.save();
        let blob = git(
            &f.repo.0,
            &["rev-parse", &format!("{}:tests/behavior.rs", f.recorded)],
        );
        std::fs::write(
            f.repo.0.join("tests/behavior.rs"),
            "#[test]\nfn stays() {}\n",
        )
        .unwrap();
        git(&f.repo.0, &["add", "--", "tests/behavior.rs"]);
        git(
            &f.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Remove the duplicate",
            ],
        );
        let removing = f.repo.head();
        if !matches!(mode, Mode::NoRecord) {
            let record = json!({
                "schema": "adlc.test-removals/1",
                "removals": [{
                    "path": "tests/behavior.rs",
                    "test": "answer",
                    "blob": blob,
                    "commit": removing,
                    "base": {"result": "passed", "log": "test answer ... ok"},
                    "head": {"result": "absent", "log": "no test named answer"},
                    "reason": {
                        "kind": "duplicate",
                        "detail": "The test duplicates the test that stays."
                    },
                    "replacement": {"path": "tests/behavior.rs", "test": "stays"}
                }]
            });
            f.head = f.repo.commit(
                &format!(".adlc/changes/{ID}/test-removals.json"),
                &record.to_string(),
            );
        } else {
            f.head = removing;
        }
        let confirmation = (!matches!(mode, Mode::NoRecord)).then(|| {
            let confirmed = matches!(mode, Mode::Confirmed);
            let record = json!({
                "schema": adlc_packs::test_removal::CONFIRMATION_SCHEMA,
                "removals": [{
                    "path": "tests/behavior.rs",
                    "test": "answer",
                    "confirmed": confirmed,
                    "reason": "The other test checks the same answer."
                }]
            });
            let mut evidence = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                &serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            evidence.name = adlc_packs::test_removal::CONFIRMATION_EVIDENCE.into();
            evidence
        });
        f.chain(STEPS, |st| {
            if st.predicate.step == "review"
                && let Some(evidence) = &confirmation
            {
                st.predicate.reviewers.push(Reviewer {
                    id: "tests".into(),
                    model: "synthetic".into(),
                    confirmed: 0,
                    dismissed: 0,
                    needs_person: 0,
                    follow_ups: 0,
                });
                st.predicate.evidence.push(evidence.clone());
            }
        });
        let report = f.report();
        match expected {
            None => {
                assert_eq!(report.verdict, Verdict::Pass, "{name}: {}", report.text);
                assert!(
                    report.text.contains(
                        "Removed branch test `answer` in `tests/behavior.rs` after the recorded head; recorded and confirmed by tests review."
                    ),
                    "{name}: {}",
                    report.text
                );
                assert!(
                    !report
                        .text
                        .contains("Tests changed after the recorded head"),
                    "{name}: {}",
                    report.text
                );
            }
            Some(finding) => {
                assert_ne!(report.verdict, Verdict::Pass, "{name}: {}", report.text);
                assert!(report.text.contains(finding), "{name}: {}", report.text);
            }
        }
    }
}
