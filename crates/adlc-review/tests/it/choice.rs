use crate::support;
use adlc_models::{ModelsConfig, Provider};
use adlc_review::step::{self, Action, Context};
use serde_json::{Value, json};
use support::{RUN, Repo, StandIn};

fn advance(repo: &Repo, provider: &dyn Provider, reviewers: &[&str], signals: &[&str]) -> Action {
    step::advance(&Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers: reviewers.iter().map(|s| (*s).into()).collect(),
        may_write: vec!["**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: signals.iter().map(|s| (*s).into()).collect(),
        config: &ModelsConfig::builtin(),
        provider: Some(provider),
        autofix: Default::default(),
        covered: None,
        production: None,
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
fn over_limit_diff_runs_spec_diff_with_spec_and_diff() {
    let repo = Repo::default();
    for n in 0..21 {
        repo.write(&format!("src/f{n}.rs"), "new line\n");
    }
    let provider = StandIn::default();
    advance(&repo, &provider, &[], &["wide-change"]);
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
fn six_reviewers_give_six_statement_entries_and_only_accessibility_gets_the_pack() {
    let repo = Repo::default();
    repo.write("db/migrations/001.sql", "new migration\n");
    repo.write("src/view.tsx", "<button>Save</button>\n");
    for n in 0..21 {
        repo.write(&format!("src/f{n}.rs"), "new line\n");
    }
    let provider = StandIn::default();
    advance(
        &repo,
        &provider,
        &["correctness", "security", "tests"],
        &["behavior-change", "wide-change"],
    );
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
    advance(&repo, &provider, &["accessibility"], &[]);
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
fn deleted_and_renamed_away_contract_paths_count() {
    let mut repo = Repo::default();
    repo.write("api/openapi.yaml", "old schema\n");
    base_config(&mut repo, json!({}));
    std::fs::rename(
        repo.top.join("api/openapi.yaml"),
        repo.top.join("src/schema.txt"),
    )
    .unwrap();
    advance(&repo, &StandIn::default(), &[], &[]);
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
        (json!({"maxReopens":21}), "review.maxReopens"),
        (json!({"maxReopens":"two"}), "review.maxReopens"),
        (json!({"timeoutSeconds":0}), "review.timeoutSeconds"),
        (
            json!({"reviewerTimeoutSeconds":86401}),
            "review.timeoutSeconds",
        ),
        (json!({"unknownKey":true}), "review.unknownKey"),
    ] {
        repo.write(".adlc/config.json", &json!({"review":value}).to_string());
        let error = adlc_review::config::rounds(&repo.top).unwrap_err();
        assert!(error.contains(key) && error.contains("retry"), "{error}");
    }
    for field in ["files", "modules"] {
        let old = json!({"review":{"reviewers":{"spec-diff":{(field): 2}}}});
        let error = adlc_review::config::parse(&old).unwrap_err();
        assert!(
            error.contains(&format!("review.reviewers.spec-diff.{field}")),
            "{error}"
        );
        assert!(
            error.contains("signals.wide-change") && error.contains("retry"),
            "{error}"
        );
        let migrated = json!({"signals":{"wide-change":{(field): 2}}}).to_string();
        adlc_signals::RepoRules::from_config_json(Some(&migrated)).unwrap();
        adlc_review::config::parse(&serde_json::from_str(&migrated).unwrap()).unwrap();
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
        folder: RUN,
        base: &repo.base,
        reviewers: vec![],
        may_write: vec![],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec![],
        config: &ModelsConfig::builtin(),
        provider: Some(&provider),
        autofix: Default::default(),
        covered: None,
        production: None,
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
fn a_change_cannot_pick_its_models_and_review_rounds_stays_valid() {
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
    adlc_review::config::check_at(&repo.top, &repo.base).unwrap();
    let text = adlc_review::config::text_at_base(&repo.top, &repo.base)
        .unwrap()
        .unwrap();
    assert!(
        text.contains("frontier") && !text.contains("cheap"),
        "{text}"
    );
}

const LAYERS_GUIDE: &str = "Check that the change follows the layer rules of the repository.";

/// A base that holds a pack with one practice that adds the reviewer `sample.layers`.
fn repo_with_practice_reviewer() -> Repo {
    let mut repo = Repo::default();
    repo.write(
        "tools/pack/pack.json",
        &json!({"schema": "adlc.external-pack/2", "id": "sample", "version": "0.1.0",
            "prose": {"reviewer": "reviewer.md"},
            "practices": [{"id": "layers", "when": {"paths": ["services/**"]},
                "review": {"focus": "architecture", "guide": "reviewer#architecture"}}]})
        .to_string(),
    );
    repo.write(
        "tools/pack/reviewer.md",
        &format!("# Sample\n\n## Architecture\n\n{LAYERS_GUIDE}\n"),
    );
    base_config(
        &mut repo,
        json!({"packs": {"use": ["accessibility", "rust-lint", "typescript-lint"],
            "external": [{"id": "sample", "path": "tools/pack"}]}}),
    );
    repo.write("src/a.rs", "changed\n");
    repo
}

#[test]
fn a_practice_reviewer_is_chosen_by_its_signal_only() {
    let repo = repo_with_practice_reviewer();
    let tree = adlc_review::snapshot::tree(&repo.top).unwrap();
    // (name, the reviewers that the run lists, the run's signals, the choice)
    type Row<'a> = (
        &'a str,
        &'a [&'a str],
        &'a [&'a str],
        Result<&'a [&'a str], &'a str>,
    );
    let rows: [Row; 5] = [
        ("no signal and not listed", &[], &[], Ok(&[])),
        (
            "the practice signal",
            &["sample.layers"],
            &["repository/sample/layers"],
            Ok(&["sample.layers"]),
        ),
        (
            "the signal alone",
            &[],
            &["repository/sample/layers"],
            Ok(&["sample.layers"]),
        ),
        (
            "listed without the signal",
            &["sample.layers"],
            &[],
            Ok(&["sample.layers"]),
        ),
        (
            "an id that no practice of the base adds",
            &["sample.other"],
            &[],
            Err("Unknown reviewer"),
        ),
    ];
    for (name, listed, signals, expected) in rows {
        let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
        let chosen = adlc_review::choose::choose(
            &repo.top,
            &repo.base,
            &tree,
            &owned(listed),
            &owned(signals),
        )
        .map(|choices| choices.into_iter().map(|c| c.reviewer).collect::<Vec<_>>());
        match expected {
            Ok(ids) => assert_eq!(chosen.unwrap(), ids, "{name}"),
            Err(text) => assert!(chosen.unwrap_err().contains(text), "{name}"),
        }
    }
}

#[test]
fn a_fix_adds_the_reviewer_of_a_practice_that_its_diff_raises() {
    // (name, the file that the fix changes, the reviewers that the fix chooses)
    for (name, path, expected) in [
        (
            "a path that the practice names",
            "services/a.rs",
            vec!["sample.layers"],
        ),
        ("a path that it does not name", "docs/a.md", vec![]),
    ] {
        let repo = repo_with_practice_reviewer();
        let base = repo.base.clone();
        repo.write(path, "the fix\n");
        support::git(&repo.top, &["add", "."]);
        support::git(
            &repo.top,
            &["-c", "commit.gpgsign=false", "commit", "-qm", "Fix"],
        );
        let head = support::git(&repo.top, &["rev-parse", "HEAD"]);
        let chosen = adlc_review::choose::for_fix(&repo.top, &base, &base, &head, &head).unwrap();
        let practice: Vec<&String> = chosen
            .iter()
            .filter(|id| id.starts_with("sample."))
            .collect();
        assert_eq!(practice, expected, "{name}: {chosen:?}");
    }
}

#[test]
fn a_practice_reviewer_gets_its_guide_as_data_and_its_findings_go_to_the_verifier() {
    let repo = repo_with_practice_reviewer();
    let provider = StandIn {
        finding: true,
        ..Default::default()
    };
    assert_eq!(
        advance(
            &repo,
            &provider,
            &["sample.layers"],
            &["repository/sample/layers"]
        ),
        Action::Continue
    );
    assert_eq!(ids(&repo), ["sample.layers"]);
    let requests = provider.requests.lock().unwrap();
    let request = requests
        .iter()
        .find(|request| request.system.contains("reviewer.sample.layers"))
        .unwrap();
    assert!(request.system.contains(LAYERS_GUIDE));
    assert!(request.system.contains("architecture"));
    assert!(request.system.contains("never removes one"));
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.results[0].id, "sample.layers");
    assert!(!state.results[0].findings.is_empty());
    // The finding waits for the verifier, as any reviewer's finding does.
    assert_eq!(state.phase, adlc_review::state::Phase::Verifying);
}
