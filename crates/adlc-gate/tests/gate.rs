#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod repo;
use adlc_evidence::*;
use adlc_gate::*;
use repo::{Repo, git, git_bytes};
use serde_json::json;
use std::cell::RefCell;

const ID: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
const STEPS: &[&str] = &[
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];
#[derive(Default)]
struct FakeComments {
    entries: RefCell<Vec<Comment>>,
    calls: RefCell<Vec<String>>,
}
impl Comments for FakeComments {
    fn author(&self) -> Result<String, Error> {
        Ok("gate-bot".into())
    }
    fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
        Ok(self
            .entries
            .borrow()
            .iter()
            .map(|c| Comment {
                id: c.id,
                author: c.author.clone(),
                body: c.body.clone(),
            })
            .collect())
    }
    fn create(&self, _: u64, body: &str) -> Result<(), Error> {
        self.calls.borrow_mut().push("POST".into());
        self.entries.borrow_mut().push(Comment {
            id: 42,
            author: "gate-bot".into(),
            body: body.into(),
        });
        Ok(())
    }
    fn edit(&self, id: u64, body: &str) -> Result<(), Error> {
        assert_eq!(id, 42);
        self.calls.borrow_mut().push("PATCH".into());
        self.entries.borrow_mut()[0].body = body.into();
        Ok(())
    }
}
struct Host(&'static str);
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
struct Fixture {
    repo: Repo,
    base: String,
    head: String,
    first: String,
    comments: FakeComments,
}
impl Fixture {
    fn new(config: &str) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(ID)).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        let base = repo.commit(".adlc/config.json", config);
        let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"standard","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}}});
        repo.commit(
            &format!(".adlc/changes/{ID}/ticket.json"),
            &ticket.to_string(),
        );
        let first = repo.commit(
            "tests/behavior.rs",
            "#[test] fn behavior() { assert!(false); }\n",
        );
        let head = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
        Self {
            repo,
            base,
            head,
            first,
            comments: FakeComments::default(),
        }
    }
    fn standard() -> Self {
        Self::new(r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#)
    }
    fn chain(&self, omit: Option<&str>, wrong: Option<&str>, signed: bool) {
        let steps: Vec<_> = STEPS.iter().copied().filter(|s| Some(*s) != omit).collect();
        self.chain_steps(&steps, signed, |_, st| {
            if st.predicate.step == "review" && wrong == Some("subject") {
                let tree = git(
                    &self.repo.0,
                    &["rev-parse", &format!("{}^{{tree}}", self.base)],
                );
                let unrelated = git(
                    &self.repo.0,
                    &["commit-tree", &tree, "-m", "Synthetic unrelated root"],
                );
                st.subject[0].digest = subject(&self.repo.0, &unrelated, None).unwrap();
            }
            if st.predicate.step == "certificate" && wrong == Some("patch") {
                st.subject[0].digest.patch_id =
                    subject(&self.repo.0, &self.first, Some(&self.base))
                        .unwrap()
                        .patch_id;
            }
        });
    }
    fn chain_steps(&self, steps: &[&str], signed: bool, edit: impl Fn(usize, &mut Statement)) {
        for (index, step) in steps.iter().enumerate() {
            let digest = subject(
                &self.repo.0,
                if *step == "test-first" {
                    &self.first
                } else {
                    &self.head
                },
                Some(&self.base),
            )
            .unwrap();
            let mut st = Statement {
                _type: STATEMENT_TYPE.into(),
                subject: vec![Subject {
                    name: "change".into(),
                    digest,
                }],
                predicate_type: PREDICATE_TYPE.into(),
                predicate: Predicate {
                    ticket: ID.into(),
                    step: (*step).into(),
                    result: StepResult::Pass,
                    signals: vec!["behavior-change".into()],
                    reviewers: vec![],
                    missing_capabilities: vec![],
                    evidence: vec![],
                    tool: Tool {
                        version: "0.0.0".into(),
                        policy: None,
                    },
                    previous: None,
                    time: "2026-11-12T00:00:00Z".into(),
                },
            };
            edit(index, &mut st);
            let commit = if *step == "plan-approval" {
                append_person(&self.repo.0, ID, st, &Signer::Unsigned)
            } else {
                append(&self.repo.0, ID, st, &Signer::Unsigned)
            }
            .unwrap();
            if signed {
                // Synthetic signature: the fake host, not a local signing tool, checks it.
                let raw = git_bytes(&self.repo.0, &["cat-file", "commit", &commit], &[]);
                let raw = String::from_utf8(raw).unwrap().replacen(
                    "\n\n",
                    "\ngpgsig synthetic-signature\n\n",
                    1,
                );
                let signed = String::from_utf8(git_bytes(
                    &self.repo.0,
                    &["hash-object", "-t", "commit", "-w", "--stdin"],
                    raw.as_bytes(),
                ))
                .unwrap();
                git(
                    &self.repo.0,
                    &["update-ref", &format!("refs/adlc/cert/{ID}"), signed.trim()],
                );
            }
        }
    }
    fn run(&self, mode: Mode, host: &Host, secret: &Secret) -> Report {
        verify(
            Input {
                base: &self.base,
                head: &self.head,
                pr: 7,
                mode: Some(mode),
                secret,
            },
            &SafeGit(self.repo.0.clone()),
            host,
            &self.comments,
        )
    }
    fn report(&self, mode: Mode) -> Report {
        self.run(
            mode,
            &Host("author@example.org"),
            &Secret::new(String::new()),
        )
    }
}
#[test]
fn complete_chain_passes() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(r.text.contains("not-checked"));
}
#[test]
fn missing_review_fails_enforce() {
    let f = Fixture::standard();
    f.chain(Some("review"), None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("review"));
}
#[test]
fn missing_review_warns() {
    let f = Fixture::standard();
    f.chain(Some("review"), None, true);
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Warn);
    assert_eq!(r.exit_code(), 0);
    assert!(r.text.contains("review"));
    assert_eq!(f.comments.calls.borrow().len(), 1);
}
#[test]
fn subject_from_another_commit_fails() {
    let f = Fixture::standard();
    f.chain(None, Some("subject"), true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("subject"), "{}", r.text);
}
#[test]
fn wrong_patch_id_fails() {
    let f = Fixture::standard();
    f.chain(None, Some("patch"), true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("patch"));
}
#[test]
fn frozen_test_edit_after_test_first_fails() {
    let mut f = Fixture::standard();
    f.head = f
        .repo
        .commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("frozen"), "{}", r.text);
}
#[test]
fn verify_executes_no_pr_file() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    let marker = f.repo.0.join("executed");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    std::fs::write(f.repo.0.join("shim"), script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            f.repo.0.join("shim"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    std::fs::write(
        f.repo.0.join(".gitattributes"),
        "* diff=hostile filter=hostile\n",
    )
    .unwrap();
    for key in [
        "diff.external",
        "diff.hostile.command",
        "diff.hostile.textconv",
        "filter.hostile.clean",
        "filter.hostile.smudge",
        "core.fsmonitor",
    ] {
        git(
            &f.repo.0,
            &["config", key, f.repo.0.join("shim").to_str().unwrap()],
        );
    }
    std::fs::write(
        f.repo.0.join(".adlc/config.json"),
        r#"{"gate":{"mode":"off"},"test":{"command":"./shim"}}"#,
    )
    .unwrap();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!marker.exists());
}
#[test]
fn second_run_edits_same_comment() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    assert_eq!(f.report(Mode::Enforce).exit_code(), 0);
    assert_eq!(f.report(Mode::Enforce).exit_code(), 0);
    assert_eq!(*f.comments.calls.borrow(), ["POST", "PATCH"]);
    assert_eq!(f.comments.entries.borrow().len(), 1);
}
#[test]
fn change_cannot_weaken_policy() {
    let mut f = Fixture::new(
        r#"{"gate":{"mode":"enforce"},"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    );
    f.head = f.repo.commit(
        ".adlc/config.json",
        r#"{"gate":{"mode":"off"},"signing":{"mode":"unsigned"}}"#,
    );
    let r = f.report(Mode::Off);
    assert_eq!(r.exit_code(), 1);
    assert!(!f.comments.calls.borrow().is_empty());
}
#[test]
fn unknown_signer_is_evidence_only() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    let r = f.run(
        Mode::Enforce,
        &Host("outside@elsewhere.org"),
        &Secret::new(String::new()),
    );
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("evidence-only"));
}
#[test]
fn unsigned_chain_reported() {
    let f = Fixture::new(r#"{"signing":{"mode":"unsigned"}}"#);
    f.chain(None, None, false);
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Warn);
    assert!(r.text.contains("unsigned"));
}
#[test]
fn no_secrets_in_output() {
    let mut f = Fixture::standard();
    let token = ["gh", "p_", &"x".repeat(36)].concat();
    f.head = f.repo.commit(&format!("{token}.rs"), "fn secret() {}\n");
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["signals"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":token,"from":"request","reason":"Synthetic unknown signal"}));
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain(None, None, true);
    let r = f.run(
        Mode::Enforce,
        &Host("author@example.org"),
        &Secret::new(token.clone()),
    );
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("***"),
        "the finding must actually exercise Secret::scrub"
    );
    assert!(!r.text.contains(&token));
    assert!(
        f.comments
            .entries
            .borrow()
            .iter()
            .all(|c| !c.body.contains(&token))
    );
}
#[test]
fn unparsable_base_config_refuses() {
    let f = Fixture::new("{");
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Refused);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("config"));
}
#[test]
fn off_posts_nothing() {
    let f = Fixture::standard();
    let r = f.report(Mode::Off);
    assert_eq!(r.verdict, Verdict::Off);
    assert_eq!(r.exit_code(), 0);
    assert_eq!(r.text.lines().count(), 1);
    assert!(f.comments.calls.borrow().is_empty());
}

#[test]
fn restored_frozen_test_still_fails() {
    let mut f = Fixture::standard();
    f.repo
        .commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
    f.head = f.repo.commit(
        "tests/behavior.rs",
        "#[test] fn behavior() { assert!(false); }\n",
    );
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("frozen"));
}

#[test]
fn organisation_mode_overrides_repository_and_cli() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/org.json", r#"{"gate":{"mode":"enforce"}}"#);
    let base = repo.commit(
        ".adlc/config.json",
        r#"{"policy":".adlc/org.json","gate":{"mode":"off"}}"#,
    );
    let head = repo.commit("source.rs", "fn changed() {}\n");
    let comments = FakeComments::default();
    let secret = Secret::new(String::new());
    let r = verify(
        Input {
            base: &base,
            head: &head,
            pr: 7,
            mode: Some(Mode::Off),
            secret: &secret,
        },
        &SafeGit(repo.0.clone()),
        &Host("author@example.org"),
        &comments,
    );
    assert_eq!(r.verdict, Verdict::Fail);
    assert!(r.text.contains("ticket"));
    assert_eq!(comments.calls.borrow().len(), 1);
}

#[test]
fn missing_base_policy_refuses_even_in_warn() {
    let f = Fixture::new(r#"{"policy":".adlc/missing.json"}"#);
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Refused);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("policy"));
}

#[test]
fn foreign_marker_comment_is_not_edited() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    f.comments.entries.borrow_mut().push(Comment {
        id: 9,
        author: "outside-author".into(),
        body: adlc_gate::comment::MARKER.into(),
    });
    assert_eq!(f.report(Mode::Enforce).exit_code(), 0);
    assert_eq!(*f.comments.calls.borrow(), ["POST"]);
    assert_eq!(f.comments.entries.borrow().len(), 2);
}

#[test]
fn review_on_base_fails() {
    let f = Fixture::standard();
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "review" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("review") && r.text.contains("patch"),
        "{}",
        r.text
    );
}

#[test]
fn review_before_unreviewed_commit_fails() {
    let mut f = Fixture::standard();
    let reviewed = f.head.clone();
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 { 43 }\n");
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "review" {
            st.subject[0].digest = subject(&f.repo.0, &reviewed, Some(&f.base)).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("review") && r.text.contains("patch"),
        "{}",
        r.text
    );
}

#[test]
fn post_build_steps_require_present_current_patch_ids() {
    for step in [
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
        "certificate",
    ] {
        let f = Fixture::standard();
        let mut steps = STEPS.to_vec();
        if step == "second-opinion" {
            steps.insert(steps.len() - 1, step);
        }
        f.chain_steps(&steps, true, |_, st| {
            if st.predicate.step == step {
                st.subject[0].digest.patch_id = None;
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.exit_code(), 1, "{step}");
        assert!(
            r.text.contains(step) && r.text.contains("patch"),
            "{step}: {}",
            r.text
        );
    }
}

#[test]
fn subject_before_pr_merge_base_fails() {
    let f = Fixture::standard();
    let older = git(&f.repo.0, &["rev-parse", &format!("{}^", f.base)]);
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "review" {
            st.subject[0].digest = subject(&f.repo.0, &older, None).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("subject"), "{}", r.text);
}

#[test]
fn plan_approval_on_base_passes() {
    let mut f = Fixture::standard();
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\nNothing else.\n\n## Appendix\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = adlc_ticket::approval::covered(&adlc_ticket::spec::parse(spec).unwrap(), &[]);
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            st.predicate.evidence = vec![EvidenceRef {
                name: "approved-plan".into(),
                digest: covered.hash(),
            }];
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn last_failed_review_overrides_earlier_pass() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "review");
    let last_review = steps.len() - 2;
    f.chain_steps(&steps, true, |i, st| {
        if i == last_review {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("review") && r.text.contains("passing"),
        "{}",
        r.text
    );
}

#[test]
fn last_passed_review_supersedes_earlier_failure() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "review");
    let first_review = steps.len() - 3;
    f.chain_steps(&steps, true, |i, st| {
        if i == first_review {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn binary_frozen_test_edit_fails() {
    let mut f = Fixture::standard();
    std::fs::create_dir_all(f.repo.0.join("tests/__tests__")).unwrap();
    let path = "tests/__tests__/snap.bin";
    for bytes in [[0xff, 0x80, 1], [0xff, 0x80, 2]] {
        std::fs::write(f.repo.0.join(path), bytes).unwrap();
        git(&f.repo.0, &["add", "--", path]);
        git(
            &f.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic binary test",
            ],
        );
        if bytes[2] == 1 {
            f.first = git(&f.repo.0, &["rev-parse", "HEAD"]);
        } else {
            f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
        }
    }
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("frozen") && r.text.contains(path),
        "{}",
        r.text
    );
}

#[test]
fn only_contract_statement_kinds_are_required() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    for step in ["plan", "questions", "premortem"] {
        ticket["steps"].as_array_mut().unwrap().push(json!(step));
    }
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    let statements: Vec<Statement> = read_chain(&f.repo.0, ID)
        .unwrap()
        .iter()
        .map(|(_, b)| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(
        statements
            .iter()
            .map(|s| s.predicate.step.as_str())
            .collect::<Vec<_>>(),
        STEPS
    );
}

#[test]
fn untrusted_names_cannot_add_lines_or_ping_in_comment() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["signals"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"unsafe\n@team `name`","from":"request","reason":"Synthetic name"}));
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain_steps(STEPS, true, |_, st| {
        st.predicate.signals.push("certificate\n@team".into())
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    let comments = f.comments.entries.borrow();
    assert_eq!(comments.len(), 1);
    let body = &comments[0].body;
    assert!(
        !body.lines().any(|line| line.starts_with("@team")),
        "{body}"
    );
    assert!(
        !body.contains("@team"),
        "untrusted mentions must be neutralized: {body}"
    );
    assert!(body.contains("`unsafe"), "names must be code spans: {body}");
}

#[test]
fn unknown_statement_kind_is_rejected_without_echoing_it() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "unsafe\n@team");
    f.chain_steps(&steps, true, |_, _| {});
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("Unknown statement step"), "{}", r.text);
    assert!(!r.text.contains("@team"));
}

#[test]
fn clean_base_merge_preserves_pre_merge_statements() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    let original_patch = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().patch_id;
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
    );
    f.base = f.repo.commit("upstream.md", "# Independent base change\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "--no-gpg-sign",
            "-m",
            "Merge synthetic base",
            &f.base,
        ],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    assert_eq!(git(&f.repo.0, &["merge-base", &f.base, &f.head]), f.base);
    assert_eq!(
        repo::output(
            &f.repo.0,
            &["merge-base", "--is-ancestor", &f.base, &f.first],
            &[]
        )
        .status
        .code(),
        Some(1)
    );
    assert_eq!(
        subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().patch_id,
        original_patch
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn superseded_build_at_earlier_commit_passes() {
    let mut f = Fixture::standard();
    let built = f.head.clone();
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 { 43 }\n");
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |index, st| {
        if index == 1 {
            st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn superseded_stale_patch_id_is_ignored() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |index, st| {
        if index == 1 {
            st.subject[0].digest.patch_id = subject(&f.repo.0, &f.first, Some(&f.base))
                .unwrap()
                .patch_id;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn last_build_with_wrong_patch_id_still_fails() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |index, st| {
        if index == 2 {
            st.subject[0].digest.patch_id = subject(&f.repo.0, &f.first, Some(&f.base))
                .unwrap()
                .patch_id;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("build") && r.text.contains("patch"),
        "{}",
        r.text
    );
}

#[test]
fn last_passing_test_first_supersedes_failed_base_subject() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain_steps(&steps, true, |index, st| {
        if index == 0 {
            st.predicate.result = StepResult::Fail;
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            // An earlier failed attempt cannot dictate the latest subject's tree.
            st.subject[0].digest.git_tree = subject(&f.repo.0, &f.first, None).unwrap().git_tree;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn last_failed_test_first_overrides_prior_pass() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain_steps(&steps, true, |index, st| {
        if index == 1 {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("Missing passing") && r.text.contains("test-first"),
        "{}",
        r.text
    );
}

#[test]
fn only_latest_test_first_freezes_files() {
    let mut f = Fixture::standard();
    let old_first = f.first.clone();
    f.first = f.repo.commit(
        "tests/behavior.rs",
        "#[test] fn revised_behavior() { assert!(false); }\n",
    );
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 { 43 }\n");
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain_steps(&steps, true, |index, st| {
        if index == 0 {
            st.subject[0].digest = subject(&f.repo.0, &old_first, Some(&f.base)).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn superseded_statement_identity_is_still_checked() {
    struct HostWithOutsideSigner {
        bad: String,
        calls: RefCell<Vec<String>>,
    }
    impl HostVerifier for HostWithOutsideSigner {
        fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
            self.calls.borrow_mut().push(sha.into());
            Host(if sha == self.bad {
                "outside@elsewhere.org"
            } else {
                "author@example.org"
            })
            .verify(sha)
        }
    }
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |_, _| {});
    let entries = read_chain(&f.repo.0, ID).unwrap();
    let host = HostWithOutsideSigner {
        bad: entries[1].0.clone(),
        calls: RefCell::new(vec![]),
    };
    let secret = Secret::new(String::new());
    let r = verify(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            secret: &secret,
        },
        &SafeGit(f.repo.0.clone()),
        &host,
        &f.comments,
    );
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("evidence-only"), "{}", r.text);
    assert_eq!(
        *host.calls.borrow(),
        entries
            .iter()
            .map(|(sha, _)| sha.clone())
            .collect::<Vec<_>>()
    );
}
