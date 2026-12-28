//! The planner and the builder get team rules from the run base only
//! (contract 11.2, "Team rules"). The reviewers' copy is checked in adlc-review.
use crate::support;
use serde_json::{Value, json};
use std::path::Path;
use support::model::{Call, Model};

fn git(repo: &Path, args: &[&str]) {
    let out = adlc_conformance::test_env::git()
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(repo: &Path, path: &str, text: &str, message: &str) {
    let file = repo.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    git(repo, &["add", "--", path]);
    git(
        repo,
        &["commit", "--no-gpg-sign", "-qm", message, "--", path],
    );
}

/// The team rules file that `brief` names, and its text.
fn rules_of(brief: &str) -> String {
    let (_, rest) = brief
        .split_once("Team rules (run base): `")
        .unwrap_or_else(|| panic!("the brief must name the team rules: {brief}"));
    let path = rest.split_once('`').unwrap().0;
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Commit base rules, start a run, then change the rules on the branch and in
/// the working tree. Returns the model, which keeps the repository, and the
/// next packet's dispatch.
fn dispatch_after_rule_edits(mut model: Model) -> (Model, Value) {
    commit(
        &model.repo,
        "REVIEW.md",
        "Base rules: name errors by the next action. See @docs/style.md\n",
        "base rules",
    );
    commit(&model.repo, "docs/style.md", "Base style.\n", "base style");
    // The builder dispatch comes at `test-first`, so the base keeps test-first on.
    commit(
        &model.repo,
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"testFirst":{"mode":"on"}}"#,
        "base config",
    );
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert!(started["run"].is_string(), "{started}");
    commit(&model.repo, "REVIEW.md", "Branch rules.\n", "branch rules");
    std::fs::write(model.repo.join("docs/style.md"), "Uncommitted style.\n").unwrap();
    std::fs::write(model.repo.join("docs/REVIEW.md"), "Untracked rules.\n").unwrap();
    let reply = model.one(Call::send("next"));
    let dispatch = reply["dispatch"].clone();
    (model, dispatch)
}

fn assert_base_rules(dispatch: &Value, role: &str) {
    assert_eq!(dispatch["role"], role, "{dispatch}");
    let brief = dispatch["brief"].as_str().unwrap();
    assert!(
        adlc::steps::word_count(brief) <= adlc::steps::MAX_INSTRUCTION_WORDS,
        "{brief}"
    );
    let rules = rules_of(brief);
    assert!(rules.contains("Base rules: name errors"), "{rules}");
    assert!(rules.contains("## docs/style.md\n\nBase style."), "{rules}");
    for edit in ["Branch rules", "Uncommitted style", "Untracked rules"] {
        assert!(!rules.contains(edit), "{role} got {edit}: {rules}");
    }
    for method in [
        "testing guide",
        "Compile a small first part",
        "more than one module of an existing test target",
        "edit tools",
    ] {
        assert!(rules.contains(method), "{role} misses {method}: {rules}");
    }
}

#[test]
fn planner_gets_base_rules_and_never_branch_or_uncommitted_edits() {
    let (_model, dispatch) = dispatch_after_rule_edits(Model::builtin("team-rules-planner"));
    assert_base_rules(&dispatch, "planner");
}

#[test]
fn builder_gets_base_rules_and_never_branch_or_uncommitted_edits() {
    let model = Model::new("team-rules-builder")
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "build-steps".into())]);
    let (_model, dispatch) = dispatch_after_rule_edits(model);
    assert_base_rules(&dispatch, "builder");
}
