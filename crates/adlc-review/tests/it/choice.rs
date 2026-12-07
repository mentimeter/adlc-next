use crate::support;
use adlc_models::{ModelsConfig, Provider};
use adlc_review::step::{self, Action, Context};
use serde_json::{Value, json};
use support::{RUN, Repo, StandIn};

fn advance(repo: &Repo, provider: &dyn Provider, reviewers: &[&str]) -> Action {
    step::advance(&Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: reviewers.iter().map(|s| (*s).into()).collect(),
        may_write: vec!["**".into()],
        frozen: vec![],
        signals: vec!["behavior-change".into()],
        config: &ModelsConfig::builtin(),
        provider: Some(provider),
    })
    .unwrap()
}
fn ids(repo: &Repo) -> Vec<String> {
    adlc_review::state::load(&repo.dir)
        .unwrap()
        .unwrap()
        .reviewers
}
fn base_config(repo: &mut Repo, config: Value) {
    repo.write(".adlc/config.json", &config.to_string());
    support::git(&repo.top, &["add", "."]);
    support::git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Reviewer settings fixture",
        ],
    );
    repo.base = support::git(&repo.top, &["rev-parse", "HEAD"]);
}

#[test]
fn reviewer_choice_vectors_pass() {
    for line in include_str!("../../../../conformance/vectors/review/reviewers.jsonl").lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let reply = adlc_review::choose::reply(&v);
        for (key, expected) in v["expect"].as_object().unwrap() {
            if key == "reasons" {
                for (reviewer, reasons) in expected.as_object().unwrap() {
                    let choice = reply["choices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|c| c["reviewer"] == *reviewer)
                        .unwrap();
                    assert_eq!(&choice["reasons"], reasons, "{}: {reviewer}", v["id"]);
                }
            } else {
                assert_eq!(&reply[key], expected, "{}: {key}", v["id"]);
            }
        }
    }
}
#[test]
fn contract_path_diff_runs_contract_with_signal_reviewers() {
    let repo = Repo::default();
    repo.write(
        "db/migrations/001.sql",
        "create table sample (id integer);\n",
    );
    advance(&repo, &StandIn::default(), &["correctness", "tests"]);
    assert_eq!(ids(&repo), ["contract", "correctness", "tests"]);
    let state: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("review.json")).unwrap()).unwrap();
    assert_eq!(
        state["chosen"][0]["reasons"][0],
        json!({"by":"path","rule":"**/migrations/**","source":"built-in","path":"db/migrations/001.sql"})
    );
}
#[test]
fn docs_only_diff_runs_none_of_the_rule_reviewers() {
    let repo = Repo::default();
    repo.write("docs/guide.md", "Guide\n");
    advance(&repo, &StandIn::default(), &[]);
    assert!(ids(&repo).is_empty());
}
#[test]
fn base_config_contract_paths_cannot_be_dropped_by_the_change() {
    let mut repo = Repo::default();
    base_config(
        &mut repo,
        json!({"review":{"reviewers":{"contract":{"paths":["public/**"]}}}}),
    );
    repo.write(".adlc/config.json", "{}");
    repo.write("public/api.rs", "new export\n");
    advance(&repo, &StandIn::default(), &[]);
    assert_eq!(ids(&repo), ["contract"]);
}
#[test]
fn over_limit_diff_runs_spec_diff_with_spec_and_diff() {
    let repo = Repo::default();
    for n in 0..21 {
        repo.write(&format!("src/f{n}.rs"), "new line\n");
    }
    let provider = StandIn::default();
    advance(&repo, &provider, &[]);
    assert_eq!(ids(&repo), ["spec-diff"]);
    let requests = provider.requests.lock().unwrap();
    let packet: Value =
        serde_json::from_str(requests[0].packet.split_once('\n').unwrap().1).unwrap();
    assert!(packet["spec"].as_str().unwrap().contains("Base spec"));
    assert_eq!(packet["files"].as_array().unwrap().len(), 21);
    assert!(
        packet["files"][0]["diff"]
            .as_str()
            .unwrap()
            .contains("+new line")
    );
}
#[test]
fn confirmed_accessibility_finding_on_tsx_is_fixed_and_rereviewed_by_the_reviewers_of_the_fix() {
    let repo = Repo::default();
    repo.write("src/view.tsx", "<button />\n");
    repo.write("src/a.rs", "other change\n");
    struct AccessibilityFinding(StandIn);
    impl Provider for AccessibilityFinding {
        fn send(
            &self,
            request: &adlc_models::ModelRequest,
        ) -> Result<adlc_models::ModelReply, adlc_models::ProviderError> {
            let mut reply = self.0.send(request)?;
            if request.system.contains("reviewer.accessibility") {
                reply.answer = json!({"findings":[{"severity":"medium","path":"src/view.tsx","line":1,"text":"Button needs an accessible name"}]});
            }
            Ok(reply)
        }
    }
    let finding = AccessibilityFinding(StandIn::default());
    assert_eq!(
        advance(&repo, &finding, &["correctness", "tests"]),
        Action::Continue
    );
    assert_eq!(ids(&repo), ["accessibility", "correctness", "tests"]);
    assert_eq!(finding.0.requests.lock().unwrap().len(), 3);
    support::confirm(&repo, "confirmed");
    assert_eq!(
        advance(&repo, &finding, &["correctness", "tests"]),
        Action::Continue
    );
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "fixer");
    repo.write("src/view.tsx", "<button>Save</button>\n");
    let clean = StandIn::default();
    assert_eq!(
        advance(&repo, &clean, &["correctness", "tests"]),
        Action::Pass
    );
    // The fix changes a `.tsx` file: its path rule chooses `accessibility` again, and its
    // `behavior-change` signal chooses `correctness` and `tests`.
    assert_eq!(ids(&repo), ["accessibility", "correctness", "tests"]);
    let requests = clean.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .any(|request| request.system.contains("reviewer.accessibility"))
    );
    let packet: Value =
        serde_json::from_str(requests[0].packet.split_once('\n').unwrap().1).unwrap();
    assert_eq!(packet["files"].as_array().unwrap().len(), 1);
    assert_eq!(packet["files"][0]["path"], "src/view.tsx");
    assert!(!requests[0].packet.contains("other change"));
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(
        terminal
            .reviewers
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["accessibility", "correctness", "tests"]
    );
}
#[test]
fn six_reviewers_give_six_statement_entries_and_only_accessibility_gets_the_pack() {
    let repo = Repo::default();
    repo.write("db/migrations/001.sql", "new migration\n");
    repo.write("src/view.tsx", "<button>Save</button>\n");
    for n in 0..21 {
        repo.write(&format!("src/f{n}.rs"), "new line\n");
    }
    let provider = StandIn::default();
    advance(&repo, &provider, &["correctness", "security", "tests"]);
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(terminal.reviewers.len(), 6);
    for request in provider.requests.lock().unwrap().iter() {
        assert_eq!(
            request.system.contains("WCAG 2.2 AA"),
            request.system.contains("reviewer.accessibility")
        );
    }
}
#[test]
fn accessibility_reviewers_get_no_pack_prose_when_the_base_leaves_the_pack_out() {
    let mut repo = Repo::default();
    base_config(
        &mut repo,
        json!({"packs": {"use": ["rust-lint", "typescript-lint"]}}),
    );
    repo.write("src/view.tsx", "<button>Save</button>\n");
    let provider = StandIn::default();
    advance(&repo, &provider, &["accessibility"]);
    let requests = provider.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|request| request.system.contains("reviewer.accessibility"))
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.system.contains("WCAG 2.2 AA"))
    );
}
#[test]
fn every_reviewer_obeys_the_family_rule() {
    let one_family = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"acme/small","mid":"acme/mid","frontier":"acme/large"}}}"#)).unwrap();
    for (config, expected_same_family) in
        [(ModelsConfig::builtin(), false), (one_family.clone(), true)]
    {
        let builder = adlc_models::resolve(&config, &adlc_models::Role::Builder);
        for spec in adlc_review::reviewers::all() {
            let reviewer = adlc_models::resolve_reviewer(
                &config,
                &adlc_models::Role::Reviewer(spec.id.clone()),
                &builder,
            );
            assert_eq!(
                reviewer.same_family,
                reviewer.model.family() == builder.model.family()
            );
            assert_eq!(reviewer.same_family, expected_same_family, "{}", spec.id);
        }
    }
    let repo = Repo::default();
    repo.write("src/view.tsx", "<button>Save</button>\n");
    let provider = StandIn::default();
    assert_eq!(
        step::advance(&Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            base: &repo.base,
            reviewers: vec![],
            may_write: vec![],
            frozen: vec![],
            signals: vec![],
            config: &one_family,
            provider: Some(&provider),
        })
        .unwrap(),
        Action::Pass
    );
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.results.len(), 1);
    assert_eq!(state.results[0].id, "accessibility");
    assert!(state.results[0].same_family);
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert!(
        terminal
            .missing_capabilities
            .contains(&"reviewer-other-family".into())
    );
}
#[test]
fn provider_review_on_virtual_aliases_records_assumed_family() {
    let config = ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"virt/frontier","mid":"virt/mid","frontier":"virt/frontier"},"virtualFamilies":["virt"]}}"#)).unwrap();
    let repo = Repo::default();
    repo.write("src/view.tsx", "<button>Save</button>\n");
    let provider = StandIn::default();
    assert_eq!(
        step::advance(&Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            base: &repo.base,
            reviewers: vec![],
            may_write: vec![],
            frozen: vec![],
            signals: vec![],
            config: &config,
            provider: Some(&provider),
        })
        .unwrap(),
        Action::Pass
    );
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.results.len(), 1);
    assert_eq!(state.results[0].model, "virt/frontier");
    assert!(!state.results[0].same_family);
    assert!(state.results[0].assumed_family);
    let terminal = step::terminal(&repo.dir).unwrap().unwrap();
    assert_eq!(terminal.missing_capabilities, ["reviewer-family-proof"]);
}
#[test]
fn old_review_state_without_chosen_still_loads() {
    let repo = Repo::default();
    advance(&repo, &StandIn::default(), &[]);
    let mut value: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("review.json")).unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("chosen");
    std::fs::write(repo.dir.join("review.json"), value.to_string()).unwrap();
    assert!(adlc_review::state::load(&repo.dir).unwrap().is_some());
}
#[test]
fn deleted_and_renamed_away_contract_paths_count() {
    let mut repo = Repo::default();
    repo.write("api/openapi.yaml", "old schema\n");
    base_config(&mut repo, json!({}));
    std::fs::rename(
        repo.top.join("api/openapi.yaml"),
        repo.top.join("src/schema.txt"),
    )
    .unwrap();
    advance(&repo, &StandIn::default(), &[]);
    assert_eq!(ids(&repo), ["contract"]);
}

#[test]
fn reviewer_settings_validation_names_the_key_and_next_action() {
    let repo = Repo::default();
    for (value, key) in [
        (
            json!({"reviewers":{"contract":{"files":2}}}),
            "review.reviewers.contract.files",
        ),
        (
            json!({"reviewers":{"spec-diff":{"files":0}}}),
            "review.reviewers.spec-diff.files",
        ),
        (
            json!({"reviewers":{"spec-diff":{"modules":10001}}}),
            "review.reviewers.spec-diff.modules",
        ),
        (
            json!({"reviewers":{"accessibility":{"paths":["../bad"]}}}),
            "review.reviewers.accessibility.paths",
        ),
        (json!({"reviewers":{"tests":{}}}), "review.reviewers.tests"),
    ] {
        repo.write(".adlc/config.json", &json!({"review":value}).to_string());
        let error = adlc_review::config::rounds(&repo.top).unwrap_err();
        assert!(error.contains(key) && error.contains("retry"), "{error}");
    }
}

#[test]
fn invalid_base_settings_refuse_before_any_provider_call() {
    let mut repo = Repo::default();
    base_config(
        &mut repo,
        json!({"review":{"reviewers":{"contract":{"files":2}}}}),
    );
    repo.write(".adlc/config.json", "{}");
    let provider = StandIn::default();
    let error = step::advance(&Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: vec![],
        may_write: vec![],
        frozen: vec![],
        signals: vec![],
        config: &ModelsConfig::builtin(),
        provider: Some(&provider),
    })
    .unwrap_err();
    assert!(error.contains("review.reviewers.contract.files"), "{error}");
    assert!(
        error.contains(&format!("base {}", &repo.base[..8])),
        "{error}"
    );
    assert!(
        error.contains("fix it on the base branch and start a new run"),
        "{error}"
    );
    assert!(provider.requests.lock().unwrap().is_empty());
    assert!(adlc_review::state::load(&repo.dir).unwrap().is_none());
}

#[test]
fn unreadable_base_and_non_directory_config_parent_do_not_use_defaults() {
    let repo = Repo::default();
    let error = adlc_review::config::at_tree(&repo.top, &"0".repeat(40), "base").unwrap_err();
    assert!(
        error.contains("base 00000000")
            && error.contains("git ls-tree")
            && error.contains("git fetch --refetch --no-filter origin"),
        "{error}"
    );
    assert!(
        !error.contains("base branch") && !error.contains("start a new run"),
        "{error}"
    );
    repo.write("link-text", "outside\n");
    let blob = support::git(&repo.top, &["hash-object", "-w", "link-text"]);
    support::git(&repo.top, &["read-tree", "--empty"]);
    support::git(
        &repo.top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "120000",
            &blob,
            ".adlc",
        ],
    );
    let tree = support::git(&repo.top, &["write-tree"]);
    let error = adlc_review::config::at_tree(&repo.top, &tree, "base").unwrap_err();
    assert!(
        error.contains("Restore .adlc as a regular directory"),
        "{error}"
    );
    support::git(&repo.top, &["read-tree", "--empty"]);
    support::git(
        &repo.top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "120000",
            &blob,
            ".adlc/config.json",
        ],
    );
    let tree = support::git(&repo.top, &["write-tree"]);
    let error = adlc_review::config::at_tree(&repo.top, &tree, "base").unwrap_err();
    assert!(
        error.contains("regular file")
            && error.contains("base ")
            && error.contains("start a new run"),
        "{error}"
    );
    assert!(!error.contains("git fetch"), "{error}");
    let error = adlc_review::config::at_tree(&repo.top, &tree, "working tree").unwrap_err();
    assert!(
        error.contains("regular file") && error.contains("working tree") && error.contains("retry"),
        "{error}"
    );
    repo.write("invalid-config", "{");
    let blob = support::git(&repo.top, &["hash-object", "-w", "invalid-config"]);
    support::git(
        &repo.top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "100644",
            &blob,
            ".adlc/config.json",
        ],
    );
    let tree = support::git(&repo.top, &["write-tree"]);
    let error = adlc_review::config::at_tree(&repo.top, &tree, "base").unwrap_err();
    assert!(
        error.contains("JSON") && error.contains("base ") && error.contains("start a new run"),
        "{error}"
    );
    assert!(!error.contains("git fetch"), "{error}");
    let missing = "1".repeat(40);
    support::git(
        &repo.top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "100644",
            &missing,
            ".adlc/config.json",
        ],
    );
    let tree = support::git(&repo.top, &["write-tree", "--missing-ok"]);
    let error = adlc_review::config::at_tree(&repo.top, &tree, "base").unwrap_err();
    assert!(
        error.contains("config blob")
            && error.contains("git cat-file")
            && error.contains("git fetch --refetch --no-filter origin"),
        "{error}"
    );
    assert!(
        !error.contains("base branch") && !error.contains("start a new run"),
        "{error}"
    );
}

#[test]
fn a_change_cannot_raise_its_rounds_limit_or_pick_its_models() {
    let mut repo = Repo::default();
    base_config(
        &mut repo,
        json!({"review": {"rounds": 1}, "models": {"roles": {"reviewer": "frontier"}}}),
    );
    repo.write(
        ".adlc/config.json",
        &json!({"review": {"rounds": 5}, "models": {"roles": {"reviewer": "cheap"}}}).to_string(),
    );
    assert_eq!(adlc_review::config::rounds(&repo.top).unwrap(), 5);
    assert_eq!(
        adlc_review::config::rounds_at(&repo.top, &repo.base).unwrap(),
        1
    );
    let text = adlc_review::config::text_at_base(&repo.top, &repo.base)
        .unwrap()
        .unwrap();
    assert!(
        text.contains("frontier") && !text.contains("cheap"),
        "{text}"
    );
    // A working tree may still lower the limit.
    base_config(&mut repo, json!({"review": {"rounds": 4}}));
    repo.write(
        ".adlc/config.json",
        &json!({"review": {"rounds": 2}}).to_string(),
    );
    assert_eq!(
        adlc_review::config::rounds_at(&repo.top, &repo.base).unwrap(),
        2
    );
}
