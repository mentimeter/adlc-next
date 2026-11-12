#[path = "../../adlc-review/tests/support/mod.rs"]
mod review_fixture;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod signing_fixture;
mod support;

use adlc_core::{
    engine::Engine,
    steps::{CheckCtx, Outcome, Step, StepTable},
};
use adlc_evidence::{Statement, StepResult};
use review_fixture::{Repo, StandIn, git};
use serde_json::{Value, json};

fn clean(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(ctx, Some(&StandIn::default()))
}
fn finding(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(
        ctx,
        Some(&StandIn {
            finding: true,
            ..Default::default()
        }),
    )
}
fn unavailable(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(ctx, None)
}

struct Run {
    repo: Repo,
    engine: Engine,
    id: String,
    base: String,
}
impl Run {
    fn new(check: fn(&CheckCtx) -> Outcome, signed: bool) -> Self {
        let repo = Repo::default();
        if signed {
            support::signing::signal_repo(&repo.top);
        }
        repo.write(".adlc/config.json", &json!({
            "signing": if signed { json!({"mode":"git","emailDomain":"example.org"}) } else { json!({"mode":"unsigned"}) },
            "models":{"strengths":{"cheap":"acme/small","mid":"acme/mid","frontier":"acme/large"}}
        }).to_string());
        git(&repo.top, &["add", "."]);
        git(
            &repo.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Synthetic review policy",
            ],
        );
        let base = git(&repo.top, &["rev-parse", "HEAD"]);
        git(
            &repo.top,
            &["update-ref", "refs/remotes/origin/main", &base],
        );
        git(
            &repo.top,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let engine = Engine::new(
            repo.top.clone(),
            StepTable::new(vec![Step {
                check,
                ..adlc_core::review_step::step()
            }])
            .unwrap(),
        );
        let started = engine.handle(
            &json!({"session":"review-statement", "op":"start", "request":"Edit guide.md"}),
        );
        let id = started["run"].as_str().unwrap().to_string();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(id);
        ticket["signals"] = json!([]);
        ticket["steps"] = json!(["review"]);
        ticket["decisions"] = json!([]);
        repo.write(
            &format!(".adlc/changes/{id}/ticket.json"),
            &ticket.to_string(),
        );
        repo.write(
            &format!(".adlc/changes/{id}/spec.md"),
            support::planning::SPEC,
        );
        repo.write("guide.md", "# Synthetic guide\n");
        let run = Self {
            repo,
            engine,
            id,
            base,
        };
        run.commit();
        run
    }
    fn commit(&self) {
        git(&self.repo.top, &["add", "."]);
        git(
            &self.repo.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Synthetic reviewed change",
            ],
        );
    }
    fn call(&self, op: &str) -> Value {
        adlc_models::stub::without_provider_env(|| {
            self.engine
                .handle(&json!({"session":"review-statement", "op":op}))
        })
    }
    fn dir(&self) -> std::path::PathBuf {
        self.repo
            .top
            .join(format!(".git/adlc-next/runs/{}", self.id))
    }
    fn reviews(&self) -> Vec<(String, Statement)> {
        adlc_evidence::read_chain(&self.repo.top, &self.id)
            .unwrap()
            .into_iter()
            .map(|(sha, bytes)| (sha, serde_json::from_slice::<Statement>(&bytes).unwrap()))
            .filter(|(_, st)| st.predicate.step == "review")
            .collect()
    }
    fn assert_rich(&self, result: StepResult) -> Statement {
        let reviews = self.reviews();
        assert_eq!(
            reviews.len(),
            1,
            "exactly one authoritative review statement"
        );
        let statement = reviews[0].1.clone();
        assert_eq!(statement.predicate.result, result);
        assert_eq!(statement.predicate.reviewers.len(), 3);
        assert!(!statement.predicate.evidence.is_empty());
        assert_eq!(
            statement.predicate.missing_capabilities,
            ["reviewer-other-family"]
        );
        assert_eq!(
            statement.subject[0].digest,
            adlc_evidence::subject(&self.repo.top, "HEAD", Some(&self.base)).unwrap()
        );
        adlc_evidence::check_chain(&self.repo.top, &self.id, &adlc_evidence::Verify::Unsigned)
            .unwrap();
        statement
    }
    fn stage_builtin_review(&mut self) {
        let dir = self.dir();
        let steps = vec![
            "review".to_string(),
            "minimal".to_string(),
            "static-checks".to_string(),
        ];
        adlc_ticket::set_run_fields(
            &self
                .repo
                .top
                .join(format!(".adlc/changes/{}/ticket.json", self.id)),
            &json!([]),
            &steps,
            "small",
            false,
        )
        .unwrap();
        self.commit();
        let table = adlc_core::steps::builtin();
        table.bind(&dir).unwrap();
        self.engine = Engine::new(self.repo.top.clone(), table);
        let ctx = CheckCtx {
            top: &self.repo.top,
            run: &self.id,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        // Prepare review through the stand-in, then resume the real builtin
        // engine's terminal-state path without any provider environment.
        assert_eq!(clean(&ctx), Outcome::Pass);
        std::fs::write(dir.join("signals.json"), json!({"base":self.base,"signals":[],"steps":steps,"notRun":[],"reviewers":[],"size":"small"}).to_string()).unwrap();
    }
}

#[test]
fn clean_pass_writes_exactly_one_rich_review_statement() {
    let run = Run::new(clean, false);
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    run.assert_rich(StepResult::Pass);
    let before = run.reviews();
    run.call("done");
    assert_eq!(run.reviews(), before);
}

#[test]
fn builtin_review_does_not_append_a_second_empty_statement() {
    let mut run = Run::new(clean, false);
    // Like the optional test-first fixture in run_passes_gate.rs, explicitly
    // schedule review without adding unrelated behavior-change requirements.
    run.stage_builtin_review();
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    run.assert_rich(StepResult::Pass);
}

#[test]
fn dirty_pass_writes_exactly_one_rich_needs_attention_statement() {
    let run = Run::new(clean, false);
    run.repo.write("guide.md", "# Uncommitted guide\n");
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        reply["notice"]
            .as_str()
            .unwrap()
            .contains("uncommitted changes"),
        "{reply}"
    );
    assert!(
        reply["notice"]
            .as_str()
            .unwrap()
            .contains("reviewed snapshot tree"),
        "{reply}"
    );
    run.assert_rich(StepResult::NeedsAttention);
}

#[test]
fn owner_handoff_writes_one_rich_statement_and_done_retry_is_idempotent() {
    let run = Run::new(finding, false);
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    let state = adlc_review::state::load(&run.dir()).unwrap().unwrap();
    let verdicts = state.results.iter().flat_map(|r| &r.findings).map(|f| json!({"id":f.id,"verdict":"dismissed","reason":"Read the cited code and ran the synthetic check"})).collect::<Vec<_>>();
    run.repo.write(
        &format!(".adlc/changes/{}/review-verdicts.json", run.id),
        &json!({"verdicts":verdicts}).to_string(),
    );
    let reply = run.call("done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let statement = run.assert_rich(StepResult::NeedsAttention);
    let reviewer = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(reviewer.dismissed, 1);
    assert_eq!(reviewer.needs_person, 1);
    let before = run.reviews();
    assert_eq!(run.call("done")["refusal"]["code"], "waiting-for-owner");
    assert_eq!(run.reviews(), before);
}

#[test]
fn rounds_limit_statement_retains_confirmed_counts_from_both_rounds() {
    let run = Run::new(finding, false);
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    for fix in ["first fix\n", "second fix\n"] {
        let state = adlc_review::state::load(&run.dir()).unwrap().unwrap();
        let verdicts = state.results.iter().flat_map(|r| &r.findings).map(|f| json!({"id":f.id,"verdict":"confirmed","reason":"Read the code and ran the synthetic check"})).collect::<Vec<_>>();
        run.repo.write(
            &format!(".adlc/changes/{}/review-verdicts.json", run.id),
            &json!({"verdicts":verdicts}).to_string(),
        );
        assert_eq!(run.call("done")["dispatch"]["role"], "fixer");
        run.repo.write("src/a.rs", fix);
        let reply = run.call("done");
        if fix == "first fix\n" {
            assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
        } else {
            assert_eq!(reply["waitingFor"], "owner", "{reply}");
        }
    }
    let statement = run.assert_rich(StepResult::NeedsAttention);
    let correctness = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(correctness.confirmed, 2);
    assert_eq!(correctness.dismissed, 0);
    assert_eq!(correctness.needs_person, 0);
}

#[test]
fn changed_head_after_review_records_tree_mismatch_instead_of_pass() {
    let run = Run::new(clean, false);
    let dir = run.dir();
    let ctx = CheckCtx {
        top: &run.repo.top,
        run: &run.id,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(clean(&ctx), Outcome::Pass);
    assert!(
        run.reviews().is_empty(),
        "only the core recorder writes statements"
    );
    run.repo.write("guide.md", "# Changed after review\n");
    run.commit();
    let reply = run.call("done");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("reviewed snapshot tree"),
        "{reply}"
    );
    run.assert_rich(StepResult::NeedsAttention);
    let before = run.reviews();
    run.call("done");
    assert_eq!(run.reviews(), before);
}

#[test]
fn changed_worktree_after_review_records_tree_mismatch_instead_of_pass() {
    let run = Run::new(clean, false);
    let dir = run.dir();
    let ctx = CheckCtx {
        top: &run.repo.top,
        run: &run.id,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(clean(&ctx), Outcome::Pass);
    assert!(run.reviews().is_empty());
    run.repo
        .write("guide.md", "# Changed after review without a commit\n");
    let reply = run.call("done");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("reviewed snapshot tree"),
        "{reply}"
    );
    run.assert_rich(StepResult::NeedsAttention);
}

#[test]
fn not_run_is_recorded_once_and_owner_continuation_never_promotes_it_to_pass() {
    let run = Run::new(unavailable, false);
    let reply = run.call("done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let before = run.reviews();
    assert_eq!(before.len(), 1);
    assert!(matches!(
        before[0].1.predicate.result,
        StepResult::NotRun { .. }
    ));
    run.call("done");
    assert_eq!(run.reviews(), before);
    let reply = run.engine.handle(&json!({"session":"review-statement", "op":"answer", "question":"not-run-review", "text":"continue"}));
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(run.reviews(), before);
}

#[test]
fn owner_statement_signing_failure_remains_retryable_before_questions() {
    if signing_fixture::isolated(
        "owner_statement_signing_failure_remains_retryable_before_questions",
    ) {
        return;
    }
    let run = Run::new(finding, true);
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    let state = adlc_review::state::load(&run.dir()).unwrap().unwrap();
    let verdicts = state.results.iter().flat_map(|r| &r.findings).map(|f| json!({"id":f.id,"verdict":"dismissed","reason":"Read code and ran the synthetic check"})).collect::<Vec<_>>();
    run.repo.write(
        &format!(".adlc/changes/{}/review-verdicts.json", run.id),
        &json!({"verdicts":verdicts}).to_string(),
    );
    let key = git(&run.repo.top, &["config", "user.signingkey"]);
    git(
        &run.repo.top,
        &[
            "config",
            "user.signingkey",
            run.repo.top.join("missing-key").to_str().unwrap(),
        ],
    );
    let refused = run.call("done");
    assert_eq!(refused["refusal"]["code"], "evidence", "{refused}");
    assert!(run.reviews().is_empty());
    let next = run.call("next");
    assert_eq!(next["waitingFor"], "agent", "{next}");
    assert!(
        next["questions"].is_null(),
        "no owner question before recording succeeds: {next}"
    );
    git(&run.repo.top, &["config", "user.signingkey", &key]);
    let reply = run.call("done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert!(!reply["questions"].as_array().unwrap().is_empty());
    run.assert_rich(StepResult::NeedsAttention);
}

#[test]
fn review_publication_retry_reuses_rich_statement_without_more_model_calls() {
    let run = Run::new(clean, false);
    // Only a throwaway local bare repository is used. No network transport.
    let remote = run.repo.top.join(".git/review-remote.git");
    git(
        &run.repo.top,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let refused = run.call("done");
    assert_eq!(refused["refusal"]["code"], "evidence", "{refused}");
    run.assert_rich(StepResult::Pass);
    let before = run.reviews();
    let spend = run.dir().join("spend.jsonl");
    assert_eq!(adlc_models::summary(&spend).unwrap().run.calls, 3);
    git(
        &run.repo.top,
        &["init", "--bare", "--quiet", remote.to_str().unwrap()],
    );
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(run.reviews(), before);
    assert_eq!(adlc_models::summary(&spend).unwrap().run.calls, 3);
    let reference = format!("refs/adlc/cert/{}", run.id);
    assert_eq!(
        git(&remote, &["rev-parse", &reference]),
        git(&run.repo.top, &["rev-parse", &reference])
    );
}

#[test]
fn clean_rich_review_statement_passes_gate_in_enforce_mode() {
    if signing_fixture::isolated("clean_rich_review_statement_passes_gate_in_enforce_mode") {
        return;
    }
    let mut run = Run::new(clean, true);
    run.stage_builtin_review();
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "minimal", "{reply}");
    assert_eq!(run.call("done")["step"], "static-checks");
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    run.assert_rich(StepResult::Pass);
    let review_sha = run.reviews()[0].0.clone();
    git(&run.repo.top, &["verify-commit", &review_sha]);
    struct Host(std::cell::RefCell<Vec<String>>);
    impl adlc_evidence::HostVerifier for Host {
        fn verify(
            &self,
            sha: &str,
        ) -> Result<adlc_evidence::HostVerification, adlc_evidence::Error> {
            self.0.borrow_mut().push(sha.into());
            Ok(adlc_evidence::HostVerification {
                sha: sha.into(),
                verified: true,
                reason: "valid".into(),
                committer_email: "a@example.org".into(),
            })
        }
    }
    struct Comments;
    impl adlc_gate::Comments for Comments {
        fn author(&self) -> Result<String, adlc_evidence::Error> {
            Ok("synthetic-bot".into())
        }
        fn list(&self, _: u64) -> Result<Vec<adlc_gate::Comment>, adlc_evidence::Error> {
            Ok(vec![])
        }
        fn create(&self, _: u64, body: &str) -> Result<(), adlc_evidence::Error> {
            assert!(body.contains("Pass"), "{body}");
            Ok(())
        }
        fn edit(&self, _: u64, _: &str) -> Result<(), adlc_evidence::Error> {
            panic!("no existing comment")
        }
    }
    let host = Host(Default::default());
    let secret = adlc_evidence::Secret::new(["synthetic", "key"].join("-"));
    let report = adlc_gate::verify(
        adlc_gate::Input {
            base: &run.base,
            head: "HEAD",
            pr: 7,
            mode: Some(adlc_gate::Mode::Enforce),
            secret: &secret,
        },
        &adlc_gate::SafeGit(run.repo.top.clone()),
        &host,
        &Comments,
    );
    assert_eq!(report.verdict, adlc_gate::Verdict::Pass, "{}", report.text);
    assert!(
        host.0.borrow().contains(&review_sha),
        "gate must authenticate the rich review statement"
    );
}
