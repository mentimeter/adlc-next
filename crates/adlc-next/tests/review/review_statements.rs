use crate::fixture as signing_fixture;
use crate::review_support as review_fixture;
use crate::support;

use adlc_core::{
    engine::Engine,
    steps::{CheckCtx, Outcome, Step, StepTable},
};
use adlc_evidence::{Statement, StepResult};
use review_fixture::{Repo, StandIn, git};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
fn dirty_check(ctx: &CheckCtx) -> Outcome {
    if ctx.on_done {
        std::fs::write(ctx.top.join("guide.md"), "# Check changed the tree\n").unwrap();
    }
    clean(ctx)
}
fn committing_check(ctx: &CheckCtx) -> Outcome {
    if ctx.on_done {
        std::fs::write(ctx.top.join("guide.md"), "# Check changed HEAD\n").unwrap();
        git(ctx.top, &["add", "."]);
        git(
            ctx.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Synthetic check commit",
            ],
        );
    }
    clean(ctx)
}
fn medium_finding(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(
        ctx,
        Some(&review_fixture::FixedReply(
            json!({"findings":[{"severity":"medium","path":"guide.md","line":1,"text":"Synthetic claim to verify"}]}),
        )),
    )
}
fn medium_finding_then_clean(ctx: &CheckCtx) -> Outcome {
    if adlc_review::state::load(ctx.state_dir)
        .unwrap()
        .is_some_and(|state| state.phase == adlc_review::state::Phase::Fixing || state.round > 1)
    {
        clean(ctx)
    } else {
        medium_finding(ctx)
    }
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
        // Signed scenarios stop at certification, as the binary's do.
        let engine = support::held_engine(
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
        let id_folder = adlc_evidence::run_folder::name(&id, None);
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(id);
        ticket["signals"] = json!([]);
        ticket["steps"] = json!(["review"]);
        ticket["decisions"] = json!([]);
        repo.write(
            &format!(".adlc/changes/{id_folder}/ticket.json"),
            &ticket.to_string(),
        );
        repo.write(
            &format!(".adlc/changes/{id_folder}/spec.md"),
            support::planning::SPEC,
        );
        repo.write("guide.md", "# Synthetic guide\n");
        let run = Self {
            repo,
            engine,
            id,
            base,
        };
        adlc_packs::test_record::accept_planner_ticket(
            &run.repo.top,
            &adlc_evidence::run_folder::name(&run.id, None),
            &run.dir(),
        )
        .unwrap();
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
        {
            self.engine
                .handle(&json!({"session":"review-statement", "op":op}))
        }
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
        self.assert_statement_rich(&statement, result);
        statement
    }
    fn assert_statement_rich(&self, statement: &Statement, result: StepResult) {
        assert_eq!(statement.predicate.result, result);
        let state = adlc_review::state::load(&self.dir()).unwrap().unwrap();
        let mut expected_reviewers = vec!["correctness", "security", "spec-diff", "tests"];
        if state
            .history
            .iter()
            .chain(&state.results)
            .any(|r| r.id == adlc_review::fix_review::ROLE)
        {
            expected_reviewers.push("fix");
            expected_reviewers.sort_unstable();
        }
        assert_eq!(
            statement
                .predicate
                .reviewers
                .iter()
                .map(|reviewer| reviewer.id.as_str())
                .collect::<Vec<_>>(),
            expected_reviewers
        );
        assert!(!statement.predicate.evidence.is_empty());
        // A statement with a harness-route answer also lacks proof of the model.
        let harness = state
            .history
            .iter()
            .chain(&state.results)
            .any(|r| r.harness);
        let mut missing = vec!["reviewer-other-family"];
        if harness {
            missing.push("reviewer-model-proof");
        }
        // A fix that no reviewer read is marked last.
        if state.unreviewed_fix {
            missing.push("fix-review");
        }
        assert_eq!(statement.predicate.missing_capabilities, missing);
        // A finish that leaves findings unfixed commits the run record on top of the checked
        // head. The statement keeps the commit before it.
        let message = git(&self.repo.top, &["log", "-1", "--format=%s", "HEAD"]);
        let checked = if message.trim() == adlc_core::run_record::COMMIT_MESSAGE {
            "HEAD^"
        } else {
            "HEAD"
        };
        assert_eq!(
            statement.subject[0].digest,
            adlc_evidence::subject(
                &self.repo.top,
                checked,
                Some(adlc_evidence::Change {
                    base: &self.base,
                    run: &self.id
                })
            )
            .unwrap()
        );
        adlc_evidence::check_chain(&self.repo.top, &self.id, &adlc_evidence::Verify::Unsigned)
            .unwrap();
    }
    fn prepare_builtin_ticket(&self) {
        let steps = vec![
            "review".to_string(),
            "minimal".to_string(),
            "static-checks".to_string(),
        ];
        let written = adlc_ticket::set_run_fields(
            &self.repo.top.join(format!(
                ".adlc/changes/{}/ticket.json",
                adlc_evidence::run_folder::name(&self.id, None)
            )),
            &json!([]),
            &steps,
            "minimal",
            false,
            None,
            None,
        )
        .unwrap();
        if let Some(written) = written {
            adlc_packs::test_record::seal_ticket(
                &self.repo.top,
                &adlc_evidence::run_folder::name(&self.id, None),
                &self.dir(),
                &written,
            )
            .unwrap();
        }
        self.commit_with("chore(plan): update plan files");
    }
    fn commit_with(&self, message: &str) {
        git(&self.repo.top, &["add", "."]);
        git(
            &self.repo.top,
            &["-c", "commit.gpgsign=false", "commit", "-qm", message],
        );
    }
    fn use_builtin(&mut self) {
        let dir = self.dir();
        let steps = vec!["review", "minimal", "static-checks"];
        // Custom tables skip signals::start. Supply its original run-start
        // baseline in both stores when switching to a signal-driven table.
        let repo = adlc_core::git::discover(&self.repo.top).unwrap();
        let mut state = adlc_core::state::load(&repo.common_dir, &self.id).unwrap();
        state.signal_base = Some(adlc_core::state::SignalBase {
            base: Some(self.base.clone()),
            start_head: Some(self.base.clone()),
        });
        let table = adlc_core::steps::builtin();
        table.bind(&dir).unwrap();
        self.engine = support::held_engine(self.repo.top.clone(), table);
        let bytes = json!({"base":self.base,"startHead":self.base,"signals":[],"steps":steps,"notRun":[],"reviewers":[],"size":"quick"}).to_string();
        state.signals_sha256 = Some(adlc_evidence::lower_hex(&Sha256::digest(bytes.as_bytes())));
        std::fs::write(dir.join("signals.json"), bytes).unwrap();
        adlc_core::state::save_atomic(&dir, &state).unwrap();
    }
    fn stage_builtin_review(&mut self) {
        self.prepare_builtin_ticket();
        let dir = self.dir();
        let ctx_folder = adlc_evidence::run_folder::name(&self.id, None);
        let ctx = CheckCtx {
            eval: None,
            top: &self.repo.top,
            run: &self.id,
            folder: &ctx_folder,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        // Prepare review through the stand-in, then resume the real builtin
        // engine's terminal-state path without any provider environment.
        assert_eq!(clean(&ctx), Outcome::Pass);
        self.use_builtin();
    }
    fn write_verdicts(&self, verdict: &str) {
        let state = adlc_review::state::load(&self.dir()).unwrap().unwrap();
        let verdicts = state.verifier_findings().iter().map(|f| json!({"id":f.id,"verdict":verdict,"reason":"Read the code and ran the synthetic check","checked":{"paths":[f.path],"commands":[{"command":"cargo test","exit":0}]}})).collect::<Vec<_>>();
        self.repo.write(
            &format!(
                ".adlc/changes/{}/review-verdicts.json",
                adlc_evidence::run_folder::name(&self.id, None)
            ),
            &json!({"verdicts":verdicts}).to_string(),
        );
    }
    fn keep_minimal_after_review(&mut self, check: fn(&CheckCtx) -> Outcome) {
        let builtin = adlc_core::steps::builtin();
        let minimal = builtin
            .steps()
            .iter()
            .find(|step| step.id == "minimal")
            .unwrap();
        let table = StepTable::new(vec![
            Step {
                check,
                ..adlc_core::review_step::step()
            },
            Step {
                id: minimal.id,
                instruction: minimal.instruction,
                may_write: minimal.may_write,
                why: minimal.why,
                check: minimal.check,
                dispatch: minimal.dispatch,
            },
        ])
        .unwrap();
        table.bind(&self.dir()).unwrap();
        self.engine = support::held_engine(self.repo.top.clone(), table);
    }
}

#[test]
fn builtin_review_refuses_an_unreadable_approval_before_packet_lookup() {
    {
        let case = "approval";
        let mut run = Run::new(clean, false);
        run.prepare_builtin_ticket();
        run.repo
            .write("tests/ready.rs", "#[test]\nfn before() {}\n");
        run.commit();
        run.base = git(&run.repo.top, &["rev-parse", "HEAD"]);
        let spec = support::planning::SPEC.replace(
            "\n---",
            "\n## Changed tests\n- `tests/ready.rs`: Rename the test.\n\n---",
        );
        run.repo.write(
            &format!(
                ".adlc/changes/{}/spec.md",
                adlc_evidence::run_folder::name(&run.id, None)
            ),
            &spec,
        );
        run.commit();
        let covered = adlc_core::planning::covered_plan(&run.repo.top, &run.id).unwrap();
        let statement =
            adlc_core::planning::approval_statement(&run.repo.top, &run.id, &covered).unwrap();
        adlc_evidence::append_person(
            &run.repo.top,
            &run.id,
            statement,
            &adlc_evidence::Signer::Unsigned,
        )
        .unwrap();
        run.repo.write("tests/ready.rs", "#[test]\nfn after() {}\n");
        run.commit();
        run.use_builtin();
        if case == "approval" {
            git(
                &run.repo.top,
                &["update-ref", &format!("refs/adlc/cert/{}", run.id), "HEAD"],
            );
        }
        let refused = run.call("done");
        assert_eq!(refused["ok"], false, "{case}: {refused}");
        let (code, text) = ("evidence", "Certificate commit");
        assert_eq!(refused["refusal"]["code"], code, "{case}: {refused}");
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(text),
            "{case}: {refused}"
        );
        assert!(!run.dir().join("review.json").exists(), "{case}: {refused}");
    }
}

#[test]
fn review_statement_keeps_patch_id_after_run_data_commit() {
    let run = Run::new(clean, false);
    let before = adlc_evidence::subject(
        &run.repo.top,
        "HEAD",
        Some(adlc_evidence::Change {
            base: &run.base,
            run: &run.id,
        }),
    )
    .unwrap();
    run.repo.write(
        &format!(
            ".adlc/changes/{}/review-r2-security.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ),
        "Reviewed the change.\n",
    );
    run.commit();
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    let statement = run.assert_rich(StepResult::Pass);
    assert_ne!(before.git_commit, statement.subject[0].digest.git_commit);
    assert_eq!(before.patch_id, statement.subject[0].digest.patch_id);
}

#[test]
fn builder_hand_back_does_not_record_a_reviewer_dispatch() {
    let run = Run::new(unavailable, false);
    let packet = run.call("done");
    let role = packet["dispatch"]["role"].as_str().unwrap();
    let reviewer = role.strip_prefix("reviewer.").unwrap();
    let record = run.dir().join(format!("review-model-r1-{reviewer}.json"));
    assert!(record.exists());
    std::fs::remove_file(&record).unwrap();
    let repo = adlc_core::git::discover(&run.repo.top).unwrap();
    let mut state = adlc_core::state::load(&repo.common_dir, &run.id).unwrap();
    state.builder = Some("builder-child".into());
    state.session = "builder-child".into();
    let packet = run.engine.packet(&state, &repo).unwrap();
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{packet}"
    );
    assert!(
        !record.exists(),
        "a dropped dispatch must not name a reviewer model"
    );
    let packet = run.call("next");
    assert_eq!(packet["dispatch"]["role"], role);
    assert!(record.exists());

    // A verifier or reviewer that calls done must not receive the next dispatch.
    let run = Run::new(unavailable, false);
    let repo = adlc_core::git::discover(&run.repo.top).unwrap();
    adlc_core::state::record_parent(&repo.common_dir, "review-child", "review-statement").unwrap();
    let child = {
        run.engine
            .handle(&json!({"session":"review-child", "op":"done"}))
    };
    assert_eq!(child["ok"], true, "{child}");
    assert!(child["dispatch"].is_null(), "{child}");
    assert!(child["dispatches"].is_null(), "{child}");
    assert!(
        child["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{child}"
    );
    let parent = run.call("next");
    assert!(
        parent["dispatch"]["role"]
            .as_str()
            .unwrap()
            .starts_with("reviewer."),
        "{parent}"
    );
}

#[test]
fn keyless_review_runs_harness_reviewers_and_records_a_rich_pass() {
    let run = Run::new(unavailable, false);
    let reply = run.call("done");
    let premature = run.call("done");
    assert_eq!(premature["refusal"]["code"], "not-ready", "{premature}");
    assert!(
        premature["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("has not answered"),
        "{premature}"
    );
    // Without saved signals, the conservative fallback includes the wide-change reviewer.
    let ids = ["correctness", "security", "spec-diff", "tests"];
    let paths = ids.map(|id| {
        format!(
            ".adlc/changes/{}/review-r1-{id}.json",
            adlc_evidence::run_folder::name(&run.id, None)
        )
    });
    let roles = reply["dispatches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["role"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(roles, ids.map(|id| format!("reviewer.{id}")), "{reply}");
    assert_eq!(reply["dispatch"], reply["dispatches"][0], "{reply}");
    assert_eq!(reply["mayWrite"], json!(paths), "{reply}");
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .contains("in parallel"),
        "{reply}"
    );
    let root = adlc_core::git::discover(&run.repo.top).unwrap().top;
    let decide = |tool: &str, args: Value| {
        run.engine.handle(
            &json!({"session":"review-statement","op":"tool-before","tool":tool,"args":args}),
        )
    };
    for path in &paths {
        assert_eq!(
            decide("write", json!({"filePath":root.join(path),"content":"{}"}))["decision"],
            "allow"
        );
        for command in [
            format!("git add -- {path}"),
            format!("git commit -m Review -- {path}"),
        ] {
            let decision = decide("bash", json!({"command":command,"workdir":root}));
            assert_eq!(decision["decision"], "allow", "{decision}");
        }
    }
    assert_eq!(
        decide(
            "write",
            json!({"filePath":root.join("guide.md"),"content":"outside"})
        )["decision"],
        "deny"
    );
    assert_eq!(
        decide(
            "bash",
            json!({"command":"git commit -m Review -- guide.md","workdir":root})
        )["decision"],
        "deny"
    );
    // Answers arrive in any order. A partial set names only the missing reviewer.
    for path in [&paths[3], &paths[2], &paths[0]] {
        run.repo
            .write(path, &json!({"findings":[],"complete":true}).to_string());
    }
    assert_eq!(run.call("done")["refusal"]["code"], "uncommitted-changes");
    run.commit();
    let partial = run.call("done");
    assert_eq!(partial["refusal"]["code"], "not-ready", "{partial}");
    let message = partial["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("reviewer.security has not answered")
            && !message.contains("reviewer.correctness")
            && !message.contains("reviewer.spec-diff")
            && !message.contains("reviewer.tests"),
        "{partial}"
    );
    run.repo.write(
        &paths[1],
        &json!({"findings":[],"complete":true}).to_string(),
    );
    run.commit();
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    let statement = run.assert_rich(StepResult::Pass);
    assert!(
        statement
            .predicate
            .missing_capabilities
            .contains(&"reviewer-model-proof".to_string())
    );
}

#[test]
fn keyless_confirmed_finding_goes_to_verifier_fixer_and_the_fix_passes() {
    let run = Run::new(unavailable, false);
    let reply = run.call("done");
    assert_eq!(reply["dispatches"].as_array().unwrap().len(), 4, "{reply}");
    for id in ["correctness", "security", "spec-diff", "tests"] {
        let findings = if id == "correctness" {
            json!([{"severity":"medium","path":"guide.md","line":1,"text":"Synthetic claim"}])
        } else {
            json!([])
        };
        run.repo.write(
            &format!(
                ".adlc/changes/{}/review-r1-{id}.json",
                adlc_evidence::run_folder::name(&run.id, None)
            ),
            &json!({"findings":findings,"complete":true}).to_string(),
        );
    }
    run.commit();
    let reply = run.call("done");
    assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
    assert_eq!(reply["dispatch"]["title"], "P5 Review · Verify", "{reply}");
    run.write_verdicts("confirmed");
    run.commit();
    let fixer = run.call("done");
    assert_eq!(fixer["dispatch"]["role"], "fixer");
    assert_eq!(fixer["dispatch"]["title"], "P5 Review · Fix");
    run.repo.write("guide.md", "# Fixed synthetic guide\n");
    run.commit();
    // No reviewer is dispatched for the fix: the step passes.
    let reply = run.call("done");
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["dispatch"].is_null(), "{reply}");
    let statement = run.assert_rich(StepResult::Pass);
    assert_eq!(
        statement
            .predicate
            .reviewers
            .iter()
            .find(|r| r.id == "correctness")
            .unwrap()
            .confirmed,
        1
    );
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

/// A review statement names the endpoint that judged it, from the run's routes. This
/// fixture pins no routes and reads no provider environment, so it is the harness route
/// (contract §9.2, "Review endpoint evidence").
#[test]
fn a_review_statement_names_its_endpoint_and_autofix_level() {
    use adlc_review::config::Autofix;
    // (name, check, level that start recorded, recorded autofix evidence)
    for (name, check, recorded, autofix) in [
        (
            "clean, older run",
            clean as fn(&CheckCtx) -> Outcome,
            None,
            "review-autofix:medium",
        ),
        // A medium finding below the run's level is a follow-up, so no verifier runs.
        (
            "medium finding at high",
            medium_finding,
            Some(Autofix::High),
            "review-autofix:high",
        ),
    ] {
        let run = Run::new(check, false);
        let repo = adlc_core::git::discover(&run.repo.top).unwrap();
        let mut state = adlc_core::state::load(&repo.common_dir, &run.id).unwrap();
        state.review_autofix = recorded;
        adlc_core::state::save_atomic(&run.dir(), &state).unwrap();
        // The review takes the level that the run recorded at start.
        let reply = run.call("done");
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        let statement = run.assert_rich(StepResult::Pass);
        let endpoints: Vec<_> = statement
            .predicate
            .evidence
            .iter()
            .filter(|entry| entry.name.starts_with("review-endpoint:"))
            .collect();
        assert_eq!(
            endpoints.len(),
            1,
            "{name}: {:?}",
            statement.predicate.evidence
        );
        assert_eq!(endpoints[0].name, "review-endpoint:harness");
        assert!(endpoints[0].digest.starts_with("sha256:"));
        let levels: Vec<_> = statement
            .predicate
            .evidence
            .iter()
            .filter(|entry| entry.name.starts_with(adlc_evidence::AUTOFIX_EVIDENCE))
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(levels, [autofix], "{name}");
        let follow_ups: u32 = statement
            .predicate
            .reviewers
            .iter()
            .map(|r| r.follow_ups)
            .sum();
        assert_eq!(follow_ups > 0, recorded == Some(Autofix::High), "{name}");
    }
}

/// Moves the modification time of `path` past the index's stat record.
fn touch_later(path: &std::path::Path) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(1)),
        )
        .unwrap();
}

/// Runs `git diff --exit-code HEAD` without letting git refresh the index.
fn unrefreshed_diff(top: &std::path::Path) -> std::process::Output {
    adlc_conformance::test_env::git()
        .args([
            "--no-optional-locks",
            "-c",
            "diff.autoRefreshIndex=false",
            "diff",
            "--exit-code",
            "HEAD",
        ])
        .current_dir(top)
        .output()
        .unwrap()
}

#[test]
fn clean_crlf_review_is_independent_of_global_autocrlf() {
    const CHILD: &str = "ADLC_REVIEW_AUTOCRLF_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = Repo::default();
        let config = home.dir.join("global-gitconfig");
        std::fs::write(&config, "[core]\n\tautocrlf = true\n").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "review_statements::clean_crlf_review_is_independent_of_global_autocrlf",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("GIT_CONFIG_GLOBAL", &config)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        adlc_conformance::test_env::relay_skips(&output.stderr);
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let run = Run::new(clean, false);
    let spec = format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&run.id, None)
    );
    // Reproduce a source fixture checked out with Windows line endings.
    run.repo.write(
        &spec,
        &support::planning::SPEC
            .replace("\r\n", "\n")
            .replace('\n', "\r\n"),
    );
    run.repo.write("guide.md", "# Synthetic CRLF fixture\n");
    run.commit();
    // Force a fresh content check instead of relying on the index's stat cache.
    touch_later(&run.repo.top.join(&spec));
    let clean = unrefreshed_diff(&run.repo.top);
    if !clean.status.success() {
        // Older git counts a stat-dirty entry as a change when it may not
        // refresh the index. Then only a probe repository tells git apart.
        let probe = Repo::default();
        touch_later(&probe.top.join("src/a.rs"));
        assert!(
            !unrefreshed_diff(&probe.top).status.success(),
            "git sees the CRLF fixture as changed: {}",
            String::from_utf8_lossy(&clean.stderr)
        );
        adlc_conformance::test_env::skip_for_missing_git_feature(
            "clean_crlf_review_is_independent_of_global_autocrlf",
            "ignore stat-only changes in `diff --exit-code` without an index refresh",
        );
    }
    assert_eq!(
        adlc_review::snapshot::tree(&run.repo.top).unwrap(),
        git(&run.repo.top, &["rev-parse", "HEAD^{tree}"])
    );
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    run.assert_rich(StepResult::Pass);
    assert_eq!(
        git(
            &run.repo.top,
            &["config", "--local", "--get", "core.autocrlf"]
        ),
        "false"
    );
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
fn dirty_review_is_refused_without_a_statement() {
    let run = Run::new(clean, false);
    run.repo.write("guide.md", "# Uncommitted guide\n");
    let reply = run.call("done");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("uncommitted changes")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Commit")
    );
    assert!(run.reviews().is_empty());
    assert!(
        !run.dir().join("review.json").exists(),
        "the check must not run on dirty input"
    );
    for _ in 0..4 {
        let retry = run.call("done");
        assert_eq!(retry["refusal"]["code"], "uncommitted-changes", "{retry}");
        assert_eq!(run.call("next")["step"], "review");
        assert_eq!(run.call("next")["waitingFor"], "agent");
        assert!(run.reviews().is_empty());
    }
    run.commit();
    assert!(run.call("done")["step"].is_null());
    run.assert_rich(StepResult::Pass);
}

#[test]
fn review_check_that_dirties_worktree_is_refused_before_statement() {
    let run = Run::new(dirty_check, false);
    let reply = run.call("done");
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(run.reviews().is_empty());
    assert_eq!(run.call("next")["step"], "review");
    assert!(
        adlc_review::step::terminal(&run.dir()).unwrap().is_some(),
        "the check ran, but its result must not be signed"
    );
}

#[test]
fn review_check_that_changes_head_is_refused_before_statement() {
    let run = Run::new(committing_check, false);
    let before = git(&run.repo.top, &["rev-parse", "HEAD"]);
    let reply = run.call("done");
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("changed HEAD"),
        "{reply}"
    );
    assert_ne!(git(&run.repo.top, &["rev-parse", "HEAD"]), before);
    assert!(git(&run.repo.top, &["status", "--porcelain"]).is_empty());
    assert!(run.reviews().is_empty());
    assert_eq!(run.call("next")["step"], "review");
}

#[test]
fn a_dismissal_writes_one_rich_pass_statement_with_no_owner_handoff() {
    let run = Run::new(finding, false);
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    let state = adlc_review::state::load(&run.dir()).unwrap().unwrap();
    let verdicts = state.verifier_findings().iter().map(|f| json!({"id":f.id,"verdict":"dismissed","reason":"Read the cited code and ran the synthetic check","checked":{"paths":[f.path],"commands":[{"command":"cargo test","exit":0}]}})).collect::<Vec<_>>();
    run.repo.write(
        &format!(
            ".adlc/changes/{}/review-verdicts.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ),
        &json!({"verdicts":verdicts}).to_string(),
    );
    run.commit();
    let reply = run.call("done");
    // The run finishes with no owner question, and the instruction never lists the disputed
    // finding.
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(
        !reply["instruction"].as_str().unwrap().contains("R1"),
        "{reply}"
    );
    // The pass reviewed the committed verdict reply, so HEAD matches the
    // reviewed snapshot and no stale-tree notice may show.
    assert!(
        !reply["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("HEAD differs from the reviewed snapshot tree"),
        "{reply}"
    );
    let statement = run.assert_rich(StepResult::Pass);
    let reviewer = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(reviewer.dismissed, 1);
    assert_eq!(reviewer.needs_person, 0);
    let disputed = &run.call("status")["reviewFindings"]["disputed"];
    assert_eq!(disputed[0]["id"], "R1", "{disputed}");
    assert_eq!(
        disputed[0]["reason"], "Read the cited code and ran the synthetic check",
        "{disputed}"
    );
}

#[test]
fn a_fixed_round_statement_keeps_its_counts_and_lists_the_fix_reviewer() {
    let run = Run::new(finding, false);
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    run.write_verdicts("confirmed");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "fixer");
    run.repo.write("src/a.rs", "fixed\n");
    run.commit();
    let reply = run.call("done");
    // The one-step run finished, with no owner question.
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    let statement = run.assert_rich(StepResult::Pass);
    assert!(
        !statement
            .predicate
            .missing_capabilities
            .iter()
            .any(|value| value == "fix-review"),
        "{:?}",
        statement.predicate.missing_capabilities
    );
    let correctness = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(correctness.confirmed, 1);
    assert_eq!(correctness.dismissed, 0);
    assert_eq!(correctness.needs_person, 0);
    assert!(
        statement
            .predicate
            .reviewers
            .iter()
            .any(|r| r.id == adlc_review::fix_review::ROLE),
        "{:?}",
        statement.predicate.reviewers
    );
}

#[test]
fn a_committed_verdict_file_stays_and_a_stale_one_refuses() {
    let run = Run::new(finding, false);
    // The branch already holds a verdict file from an earlier round.
    let path = run.repo.top.join(format!(
        ".adlc/changes/{}/review-verdicts.json",
        adlc_evidence::run_folder::name(&run.id, None)
    ));
    run.repo.write(
        &format!(
            ".adlc/changes/{}/review-verdicts.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ),
        "{\"verdicts\":[]}",
    );
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    let reply = std::fs::read(&path).unwrap();
    let packet = run.call("done");
    assert_eq!(packet["dispatch"]["role"], "verifier", "{packet}");
    assert_eq!(std::fs::read(&path).unwrap(), reply);
    assert!(git(&run.repo.top, &["status", "--porcelain"]).is_empty());
    let stale = run.call("done");
    assert_eq!(stale["refusal"]["code"], "not-ready", "{stale}");
    assert!(
        stale["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("verdict"),
        "{stale}"
    );
    assert!(run.reviews().is_empty());
    run.write_verdicts("confirmed");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "fixer");
}

#[test]
fn changed_head_after_review_records_tree_mismatch_instead_of_pass() {
    let run = Run::new(clean, false);
    let dir = run.dir();
    let ctx_folder = adlc_evidence::run_folder::name(&run.id, None);
    let ctx = CheckCtx {
        eval: None,
        top: &run.repo.top,
        run: &run.id,
        folder: &ctx_folder,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(clean(&ctx), Outcome::Pass);
    assert!(
        run.reviews().is_empty(),
        "only ADLC's recorder writes statements"
    );
    run.repo.write("guide.md", "# Changed after review\n");
    run.commit();
    let reply = run.call("done");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(run.call("next")["step"], "review");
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
fn changed_worktree_after_review_is_refused_without_statement() {
    let run = Run::new(clean, false);
    let dir = run.dir();
    let ctx_folder = adlc_evidence::run_folder::name(&run.id, None);
    let ctx = CheckCtx {
        eval: None,
        top: &run.repo.top,
        run: &run.id,
        folder: &ctx_folder,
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
    assert_eq!(run.call("next")["step"], "review");
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(run.reviews().is_empty());
    run.commit();
    let reply = run.call("done");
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
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let run = Run::new(unavailable, false);
    run.call("done");
    // An older binary saved an unavailable review when no key was configured.
    let path = run.dir().join("review.json");
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    legacy["phase"] = json!("notrun");
    legacy["not_run_reason"] =
        json!("No review provider key. Configure the provider, then start a new run.");
    std::fs::write(path, legacy.to_string()).unwrap();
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
        "review_statements::owner_statement_signing_failure_remains_retryable_before_questions",
    ) {
        return;
    }
    let run = Run::new(finding, true);
    run.repo.write("src/a.rs", "changed\n");
    run.commit();
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    // Hand over to the owner, as a failed review eval does. A dismissal no longer does.
    let mut state = adlc_review::state::load(&run.dir()).unwrap().unwrap();
    state.phase = adlc_review::state::Phase::Owner;
    state.owner_reason = Some("Synthetic handover. Ask the owner to inspect it.".into());
    state.to = adlc_review::snapshot::tree(&run.repo.top).unwrap();
    adlc_review::state::save(&run.dir(), &state).unwrap();
    // A clone-local signing program path is refused before git runs. A key that git cannot
    // use falls back to unsigned instead, so it does not fail the write.
    git(
        &run.repo.top,
        &[
            "config",
            "gpg.program",
            run.repo
                .top
                .join("missing-signing-program")
                .to_str()
                .unwrap(),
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
    git(&run.repo.top, &["config", "--unset", "gpg.program"]);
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
    assert_eq!(adlc_models::summary(&spend).unwrap().run.calls, 4);
    git(
        &run.repo.top,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=master",
            remote.to_str().unwrap(),
        ],
    );
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(run.reviews(), before);
    assert_eq!(adlc_models::summary(&spend).unwrap().run.calls, 4);
    let reference = format!("refs/adlc/cert/{}", run.id);
    assert_eq!(
        git(&remote, &["rev-parse", &reference]),
        git(&run.repo.top, &["rev-parse", &reference])
    );
    assert_eq!(
        git(
            &remote,
            &["rev-parse", &format!("refs/adlc/reviewed/{}", run.id)]
        ),
        git(&run.repo.top, &["rev-parse", "HEAD"])
    );
}

#[test]
fn clean_rich_review_statement_passes_gate_in_enforce_mode() {
    if signing_fixture::isolated(
        "review_statements::clean_rich_review_statement_passes_gate_in_enforce_mode",
    ) {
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
    assert_gate_passes(&run);
}

fn assert_gate_passes(run: &Run) {
    let review_sha = run.reviews().last().unwrap().0.clone();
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
        fn author(&self) -> Result<Option<String>, adlc_evidence::Error> {
            Ok(Some("synthetic-bot".into()))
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
    let redactor = adlc_evidence::Secret::new(["synthetic", "key"].join("-"));
    let report = adlc_gate::verify(
        adlc_gate::Input {
            base: &run.base,
            head: "HEAD",
            pr: 7,
            mode: Some(adlc_gate::Mode::Enforce),
            redactor: &redactor,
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
    assert!(
        run.reviews()
            .iter()
            .all(|(sha, _)| host.0.borrow().contains(sha)),
        "gate must authenticate every review statement"
    );
}

fn assert_pending_review_can_finish_after_commit(run: &mut Run, expected_confirmed: u32) {
    let before = run.reviews();
    assert!(before.is_empty(), "dirty checks must not create statements");
    let saved = std::fs::read(run.dir().join("review.json")).unwrap();
    let evidence = adlc_review::state::load(&run.dir())
        .unwrap()
        .unwrap()
        .evidence;
    let calls = adlc_models::summary(&run.dir().join("spend.jsonl"))
        .unwrap()
        .run
        .calls;
    for _ in 0..4 {
        let retry = run.call("done");
        assert_eq!(retry["refusal"]["code"], "uncommitted-changes", "{retry}");
        assert!(
            retry["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("Commit"),
            "{retry}"
        );
        assert_eq!(run.call("next")["step"], "review");
        assert_eq!(run.call("next")["waitingFor"], "agent");
        assert_eq!(run.reviews(), before);
        assert_eq!(
            std::fs::read(run.dir().join("review.json")).unwrap(),
            saved,
            "dirty done must not advance the review state"
        );
        assert_eq!(
            adlc_models::summary(&run.dir().join("spend.jsonl"))
                .unwrap()
                .run
                .calls,
            calls
        );
    }
    run.commit();
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "minimal", "{reply}");
    let reviews = run.reviews();
    assert_eq!(
        reviews.len(),
        1,
        "only the committed check creates a statement"
    );
    run.assert_statement_rich(&reviews[0].1, StepResult::Pass);
    assert_eq!(
        reviews[0]
            .1
            .predicate
            .reviewers
            .iter()
            .map(|r| r.confirmed)
            .sum::<u32>(),
        expected_confirmed
    );
    assert!(
        evidence
            .iter()
            .all(|entry| reviews[0].1.predicate.evidence.contains(entry)),
        "the statement must retain all earlier review evidence"
    );
    assert_eq!(
        adlc_models::summary(&run.dir().join("spend.jsonl"))
            .unwrap()
            .run
            .calls,
        if expected_confirmed == 0 {
            // The committed dismissal gets one provider check.
            calls + 1
        } else {
            // No reviewer reads the committed fix.
            calls
        },
        "only the committed verdicts may trigger a provider call"
    );
    run.use_builtin();
    assert_eq!(run.call("done")["step"], "static-checks");
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(run.reviews(), reviews);
    assert_gate_passes(run);
}

#[test]
fn verified_pass_waits_for_verdict_commit_then_records_pass_and_passes_gate() {
    if signing_fixture::isolated(
        "review_statements::verified_pass_waits_for_verdict_commit_then_records_pass_and_passes_gate",
    ) {
        return;
    }
    let mut run = Run::new(medium_finding, true);
    run.prepare_builtin_ticket();
    run.keep_minimal_after_review(medium_finding);
    let verifying = run.call("done");
    assert_eq!(verifying["dispatch"]["role"], "verifier", "{verifying}");
    assert!(
        verifying["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("Commit"),
        "{verifying}"
    );
    run.write_verdicts("dismissed");
    let reply = run.call("done");
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(run.reviews().is_empty());
    assert_pending_review_can_finish_after_commit(&mut run, 0);
}

#[test]
fn review_fix_waits_for_commit_then_records_pass_and_passes_gate() {
    if signing_fixture::isolated(
        "review_statements::review_fix_waits_for_commit_then_records_pass_and_passes_gate",
    ) {
        return;
    }
    let mut run = Run::new(medium_finding_then_clean, true);
    run.prepare_builtin_ticket();
    run.keep_minimal_after_review(medium_finding_then_clean);
    assert_eq!(run.call("done")["dispatch"]["role"], "verifier");
    run.write_verdicts("confirmed");
    assert_eq!(run.call("done")["refusal"]["code"], "uncommitted-changes");
    assert!(run.reviews().is_empty());
    run.commit();
    let fixing = run.call("done");
    assert_eq!(fixing["dispatch"]["role"], "fixer", "{fixing}");
    assert!(
        fixing["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("Commit"),
        "{fixing}"
    );
    run.repo.write("guide.md", "# Fixed synthetic guide\n");
    let reply = run.call("done");
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert!(
        run.call("next")["instruction"]
            .as_str()
            .unwrap()
            .contains("Commit"),
        "{reply}"
    );
    assert_eq!(
        adlc_review::state::load(&run.dir()).unwrap().unwrap().round,
        1
    );
    assert_pending_review_can_finish_after_commit(&mut run, 4);
}

#[test]
fn only_a_person_waiver_records_a_continue_past_a_not_run_step() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let run = Run::new(unavailable, false);
    run.call("done");
    // The review saved as not run, as when no review provider key is configured.
    let path = run.dir().join("review.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["phase"] = json!("notrun");
    saved["not_run_reason"] = json!("Synthetic: no review provider key.");
    std::fs::write(path, saved.to_string()).unwrap();
    let reply = run.call("done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let reviews = run.reviews();
    let [(_, not_run)] = reviews.as_slice() else {
        panic!("one not-run review statement");
    };
    let StepResult::NotRun { reason } = &not_run.predicate.result else {
        panic!("the review did not run");
    };
    // The agent's own continue adds no statement.
    let reply = run.engine.handle(&json!({"session":"review-statement", "op":"answer", "question":"not-run-review", "text":"continue"}));
    assert_eq!(reply["ok"], true, "{reply}");
    let length = adlc_evidence::read_chain(&run.repo.top, &run.id)
        .unwrap()
        .len();
    let repo = adlc_core::git::discover(&run.repo.top).unwrap();
    // Steps outside the waivable set, and steps with no not-run statement, are refused.
    for (step, code) in [
        ("plan-approval", "bad-request"),
        ("certificate", "bad-request"),
        ("mutation", "nothing-to-waive"),
    ] {
        let refusal = adlc_core::waive::waive(&repo, &run.id, step, &mut |_| true).unwrap_err();
        assert_eq!(refusal.code, code, "{step}: {}", refusal.message);
    }
    // A cancelled waiver signs nothing.
    let mut shown = String::new();
    let refusal = adlc_core::waive::waive(&repo, &run.id, "review", &mut |text| {
        shown = text.into();
        false
    })
    .unwrap_err();
    assert_eq!(refusal.code, "waiver-cancelled");
    assert!(shown.contains(reason.as_str()), "{shown}");
    assert_eq!(
        adlc_evidence::read_chain(&run.repo.top, &run.id)
            .unwrap()
            .len(),
        length
    );
    let commit = adlc_core::waive::waive(&repo, &run.id, "review", &mut |_| true).unwrap();
    assert_eq!(
        adlc_evidence::actor(&run.repo.top, &commit).unwrap(),
        "person"
    );
    let entries = adlc_evidence::read_chain(&run.repo.top, &run.id).unwrap();
    assert_eq!(entries.len(), length + 1);
    let (last, bytes) = entries.last().unwrap();
    assert_eq!(*last, commit);
    let waiver: Statement = serde_json::from_slice(bytes).unwrap();
    assert_eq!(waiver.predicate.step, adlc_evidence::WAIVER_STEP);
    assert!(!waiver.predicate.eval);
    let not_run_bytes = &entries
        .iter()
        .find(|(sha, _)| *sha == reviews[0].0)
        .unwrap()
        .1;
    assert_eq!(
        adlc_evidence::waived(&waiver.predicate.evidence),
        Some(("review", adlc_evidence::sha256(not_run_bytes).as_str()))
    );
    // The review stays not-run; the waiver never promotes it to pass.
    assert_eq!(run.reviews(), reviews);
    // A second waiver of the same statement returns the first.
    let again = adlc_core::waive::waive(&repo, &run.id, "review", &mut |_| {
        panic!("an existing waiver needs no new confirmation")
    })
    .unwrap();
    assert_eq!(again, commit);
    let log = std::fs::read_to_string(run.dir().join("log.jsonl")).unwrap();
    let event = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["event"] == "not-run-waived")
        .expect("a not-run-waived event");
    assert_eq!(event["by"], "person");
    assert_eq!(event["step"], "review");
    assert_eq!(event["commit"], json!(commit));
    // Later calls neither record the not-run review again nor promote it.
    let reply = run.call("done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(run.reviews(), reviews);
    let after = adlc_evidence::read_chain(&run.repo.top, &run.id).unwrap();
    assert_eq!(after[..entries.len()], entries[..]);
    assert!(
        after[entries.len()..].iter().all(|(_, bytes)| {
            let st: Statement = serde_json::from_slice(bytes).unwrap();
            st.predicate.step != "review" && st.predicate.step != adlc_evidence::WAIVER_STEP
        }),
        "{after:?}"
    );
}
