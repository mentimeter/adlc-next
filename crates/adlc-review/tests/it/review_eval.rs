//! The review eval compares review with base and head team rules (contract
//! §11.2, "Review eval"). A stand-in provider plays the reviewers.
use crate::support;
use adlc_models::{ModelReply, ModelRequest, ModelsConfig, Provider, ProviderError, Usage};
use adlc_review::eval::{self, Eval, Options, Outcome};
use serde_json::json;
use std::sync::Mutex;
use support::{Repo, git};

const AUTH_RULE: &str = "Check auth on every handler.";

/// Catches the security example only while the rules ask for auth checks, the
/// planted bug always, and the R7 probe only while a rule names R7.
#[derive(Default)]
struct Reviewers {
    calls: Mutex<usize>,
}
impl Provider for Reviewers {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        *self.calls.lock().unwrap() += 1;
        assert!(request.system.contains(eval::CITE_RULE));
        let packet = &request.packet;
        let mut findings = vec![];
        if request.system.contains("reviewer.security")
            && packet.contains("src/handler.rs")
            && packet.contains(AUTH_RULE)
        {
            findings.push(
                json!({"severity":"high","path":"src/handler.rs","line":1,"text":"No auth check."}),
            );
        }
        if request.system.contains("reviewer.correctness") {
            if packet.contains("src/bug.rs") {
                findings.push(
                    json!({"severity":"high","path":"src/bug.rs","line":1,"text":"Off by one."}),
                );
            }
            if packet.contains("src/probe.rs") && packet.contains("[rule:R7]") {
                findings.push(json!({"severity":"medium","path":"src/probe.rs","line":1,"text":"Breaks [rule:R7]."}));
            }
        }
        Ok(ModelReply {
            answer: json!({ "findings": findings }),
            usage: Usage {
                tokens_in: 1,
                tokens_out: 1,
                cost_usd: Some(0.01),
            },
            model: request.model.as_str().into(),
            id: None,
        })
    }
}

fn patch(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+changed\n"
    )
}

fn example(repo: &Repo, id: &str, path: &str, expect: serde_json::Value) {
    repo.write(
        &format!(".adlc/review-evals/{id}/change.patch"),
        &patch(path),
    );
    repo.write(
        &format!(".adlc/review-evals/{id}/expect.json"),
        &expect.to_string(),
    );
}

fn commit(repo: &Repo, message: &str) -> String {
    git(&repo.top, &["add", "-A"]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", message],
    );
    git(&repo.top, &["rev-parse", "HEAD"])
}

/// A base with team rules and four examples.
fn base(repo: &Repo) -> String {
    repo.write("REVIEW.md", &format!("{AUTH_RULE}\n"));
    example(
        repo,
        "security",
        "src/handler.rs",
        json!({"kind":"security","path":"src/handler.rs","line":1}),
    );
    example(
        repo,
        "bug",
        "src/bug.rs",
        json!({"kind":"bug","path":"src/bug.rs","line":1}),
    );
    example(repo, "clean", "src/clean.rs", json!({"kind":"clean"}));
    example(
        repo,
        "probe-r7",
        "src/probe.rs",
        json!({"kind":"probe","path":"src/probe.rs","line":1,"rule":"R7"}),
    );
    commit(repo, "Eval base")
}

fn run(
    repo: &Repo,
    base: &str,
    head: &str,
    provider: Option<&dyn Provider>,
    options: Options,
) -> eval::Report {
    let work = repo.dir.join("review-eval");
    eval::run(&Eval {
        top: &repo.top,
        base,
        head,
        provider,
        config: &ModelsConfig::builtin(),
        work_dir: &work,
        options,
    })
    .unwrap()
}

#[test]
fn no_rule_change_skips_without_a_model_call() {
    let repo = Repo::default();
    let base = base(&repo);
    repo.write("src/a.rs", "changed\n");
    let head = commit(&repo, "Code only");
    let provider = Reviewers::default();
    let report = run(&repo, &base, &head, Some(&provider), Options::default());
    assert_eq!(report.outcome, Outcome::Skip);
    assert_eq!(*provider.calls.lock().unwrap(), 0);
}

#[test]
fn a_new_rule_that_review_catches_passes_and_the_cache_saves_calls() {
    let repo = Repo::default();
    let base = base(&repo);
    repo.write(
        "REVIEW.md",
        &format!("{AUTH_RULE}\n[rule:R7] Keep probes clean.\n"),
    );
    let head = commit(&repo, "New rule");
    let provider = Reviewers::default();
    let report = run(&repo, &base, &head, Some(&provider), Options::default());
    assert_eq!(report.outcome, Outcome::Pass, "{report:?}");
    assert_eq!(
        report.line(),
        "security catches 3/3 → 3/3 · planted bugs 3/3 → 3/3 · false flags 0 → 0 · new rule R7 caught 3/3"
    );
    let calls = *provider.calls.lock().unwrap();
    assert!(calls > 0);
    let again = run(&repo, &base, &head, Some(&provider), Options::default());
    assert_eq!(again.line(), report.line());
    assert_eq!(
        *provider.calls.lock().unwrap(),
        calls,
        "cached trials make no call"
    );
}

#[test]
fn weakened_rules_that_drop_a_security_catch_block() {
    let repo = Repo::default();
    let base = base(&repo);
    repo.write("REVIEW.md", "Be brief.\n");
    let head = commit(&repo, "Weaker rules");
    let report = run(
        &repo,
        &base,
        &head,
        Some(&Reviewers::default()),
        Options::default(),
    );
    assert_eq!(report.outcome, Outcome::Block, "{report:?}");
    assert_eq!(report.exit_code(), 1);
    assert!(report.line().starts_with("security catches 3/3 → 0/3"));
}

#[test]
fn a_new_rule_without_a_caught_probe_blocks() {
    let repo = Repo::default();
    let base = base(&repo);
    repo.write(
        "REVIEW.md",
        &format!("{AUTH_RULE}\n[rule:R9] A rule with no probe.\n"),
    );
    let head = commit(&repo, "Unprobed rule");
    let report = run(
        &repo,
        &base,
        &head,
        Some(&Reviewers::default()),
        Options::default(),
    );
    assert_eq!(report.outcome, Outcome::Block);
    assert!(
        report.reasons.iter().any(|r| r.contains("R9")),
        "{report:?}"
    );
}

#[test]
fn rules_and_examples_changed_together_need_the_owner_and_use_base_examples() {
    let repo = Repo::default();
    let base = base(&repo);
    repo.write("REVIEW.md", "Be brief.\n");
    // Weakening the answer on the branch does not change the eval's examples.
    example(&repo, "security", "src/handler.rs", json!({"kind":"clean"}));
    let head = commit(&repo, "Rules and examples");
    let report = run(
        &repo,
        &base,
        &head,
        Some(&Reviewers::default()),
        Options::default(),
    );
    assert_eq!(report.outcome, Outcome::NeedsOwner);
    assert!(report.line().starts_with("security catches 3/3 → 0/3"));
}

#[test]
fn the_cost_cap_and_a_missing_provider_stop_the_eval_as_partial() {
    let repo = Repo::default();
    let base = base(&repo);
    repo.write("REVIEW.md", &format!("{AUTH_RULE}\nAlso name errors.\n"));
    let head = commit(&repo, "More rules");
    let capped = run(
        &repo,
        &base,
        &head,
        Some(&Reviewers::default()),
        Options {
            trials: 3,
            max_cost_usd: 0.0,
        },
    );
    assert_eq!(capped.outcome, Outcome::Partial);
    let without = run(&repo, &base, &head, None, Options::default());
    assert_eq!(without.outcome, Outcome::Partial);
    assert_eq!(without.exit_code(), 1);
}

#[test]
fn team_lint_rules_must_pass_their_examples() {
    let repo = Repo::default();
    let base = base(&repo);
    let rule = r#"{"schema":"adlc.lint/1","rules":[{"id":"no-todo","severity":"error","message":"No TODO.","fix":"Remove it.","pattern":"TODO"}]}"#;
    let examples = r#"{"no-todo":{"path":"src/a.ts","match":["// TODO x"],"noMatch":["run();"]}}"#;
    let bad = r#"{"no-todo":{"path":"src/a.ts","match":["// FIXME x"]}}"#;
    repo.write(
        "REVIEW.md",
        &format!(
            "{AUTH_RULE}\n```adlc-lint\n{rule}\n```\n```adlc-lint-examples\n{examples}\n```\n"
        ),
    );
    let good = commit(&repo, "Lint rule");
    let report = run(
        &repo,
        &base,
        &good,
        Some(&Reviewers::default()),
        Options::default(),
    );
    assert!(report.lint_examples.is_empty(), "{report:?}");
    assert_eq!(report.outcome, Outcome::Pass);
    repo.write(
        "REVIEW.md",
        &format!("{AUTH_RULE}\n```adlc-lint\n{rule}\n```\n```adlc-lint-examples\n{bad}\n```\n"),
    );
    let head = commit(&repo, "Bad example");
    let report = run(
        &repo,
        &base,
        &head,
        Some(&Reviewers::default()),
        Options::default(),
    );
    assert_eq!(report.outcome, Outcome::Block);
    assert_eq!(
        report.lint_examples,
        ["team-no-todo does not flag `// FIXME x` in src/a.ts, as REVIEW.md expects it to."]
    );
}

fn advance(repo: &Repo, provider: &dyn Provider) -> adlc_review::step::Action {
    adlc_review::step::advance(&adlc_review::step::Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: support::RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["**".into()],
        frozen: vec![],
        signals: vec!["behavior-change".into()],
        config: &ModelsConfig::builtin(),
        provider: Some(provider),
    })
    .unwrap()
}

fn eval_evidence(repo: &Repo) -> Vec<String> {
    adlc_review::state::load(&repo.dir)
        .unwrap()
        .unwrap()
        .evidence
        .iter()
        .filter(|e| e.name == eval::EVIDENCE)
        .map(|e| e.digest.clone())
        .collect()
}

#[test]
fn a_run_review_records_the_eval_of_a_rule_change() {
    let repo = Repo::default();
    repo.write("REVIEW.md", "Base rules only.\nAlso name errors.\n");
    let provider = support::StandIn::default();
    assert_eq!(advance(&repo, &provider), adlc_review::step::Action::Pass);
    assert_eq!(eval_evidence(&repo).len(), 1);
    // A later call on the same tree does not run the eval again.
    assert_eq!(advance(&repo, &provider), adlc_review::step::Action::Pass);
    assert_eq!(eval_evidence(&repo).len(), 1);
}

#[test]
fn a_run_review_without_a_rule_change_records_no_eval() {
    let repo = Repo::default();
    repo.write("src/a.rs", "changed\n");
    let provider = support::StandIn::default();
    assert_eq!(advance(&repo, &provider), adlc_review::step::Action::Pass);
    assert!(eval_evidence(&repo).is_empty());
}

#[test]
fn a_blocked_eval_in_a_run_goes_to_the_owner() {
    let repo = Repo::default();
    repo.write(
        "REVIEW.md",
        "Base rules only.\n[rule:R9] A rule with no probe.\n",
    );
    let provider = support::StandIn::default();
    let action = advance(&repo, &provider);
    let adlc_review::step::Action::Owner(notice) = action else {
        panic!("expected an owner handover, got {action:?}");
    };
    assert!(notice.contains("ended block"), "{notice}");
    assert!(notice.contains("R9"), "{notice}");
    assert_eq!(eval_evidence(&repo).len(), 1);
}

/// Finds nothing and charges $5 a call, so the default $2 cap stops an eval.
struct Costly;
impl Provider for Costly {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        Ok(ModelReply {
            answer: json!({"findings": []}),
            usage: Usage {
                tokens_in: 1,
                tokens_out: 1,
                cost_usd: Some(5.0),
            },
            model: request.model.as_str().into(),
            id: None,
        })
    }
}

#[test]
fn a_capped_eval_in_a_run_refuses_and_names_the_cap_setting() {
    let mut repo = Repo::default();
    example(
        &repo,
        "bug",
        "src/bug.rs",
        json!({"kind":"bug","path":"src/bug.rs","line":1}),
    );
    repo.base = commit(&repo, "Example");
    std::fs::write(repo.dir.join("base"), &repo.base).unwrap();
    repo.write("REVIEW.md", "Base rules only.\nAlso name errors.\n");
    let error = adlc_review::step::advance(&adlc_review::step::Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: support::RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into()],
        may_write: vec!["**".into()],
        frozen: vec![],
        signals: vec!["behavior-change".into()],
        config: &ModelsConfig::builtin(),
        provider: Some(&Costly),
    })
    .unwrap_err();
    assert!(error.contains("stopped before every trial ran"), "{error}");
    assert!(error.contains("Raise review.evalMaxCost"), "{error}");
}
