use crate::support;

use serde_json::json;
use support::model::{Call, Model};

#[test]
fn acting_cli_variables_are_denied_in_a_broad_step() {
    use adlc_core::steps::{CheckCtx, Outcome, Step, StepTable};
    let repo = support::scratch_repo("guard-acting-variables");
    let commit = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"])
        .output()
        .unwrap();
    assert!(
        commit.status.success(),
        "{}",
        String::from_utf8_lossy(&commit.stderr)
    );
    // Keep the shared Git directory outside the worktree. Otherwise the core
    // freezes it, and the separate scope rule denies every unknown shell target.
    let linked = repo.join("linked");
    let worktree = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args([
            "worktree",
            "add",
            "-b",
            "synthetic",
            linked.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        worktree.status.success(),
        "{}",
        String::from_utf8_lossy(&worktree.stderr)
    );
    let table = StepTable::new(vec![Step {
        id: "build",
        instruction: "Work on the change.",
        may_write: &["**"],
        why: "Exercise the broad guard.",
        check: |_: &CheckCtx| Outcome::Pass,
        dispatch: None,
    }])
    .unwrap();
    let engine = adlc_core::engine::Engine::new(linked, table);
    let start = support::handle(
        &engine,
        &json!({"op":"start","session":"s-1","request":"Add a note"}),
    );
    assert_eq!(start["ok"], true, "{start}");
    for command in [
        r#". ./v.sh; adlc-next settings set "$K" "$V""#,
        r#"adlc-next settings set "$K" on"#,
        r#"adlc-next settings set owner.away "$V""#,
        r#"adlc-next stop "$R""#,
        "adlc-next $X",
        r#"adlc-next why "$V""#,
        r#"adlc-next dashboard "$V""#,
        r#"adlc-next dash "$V""#,
        r#"adlc-next report --run "$RUN""#,
        r#"adlc-next --run "$RUN" report"#,
        r#"adlc-next version "$V""#,
    ] {
        let reply = support::handle(
            &engine,
            &json!({"op":"tool-before","session":"s-1","tool":"bash","args":{"command":command}}),
        );
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    }
    let reply = support::handle(
        &engine,
        &json!({"op":"tool-before","session":"s-1","tool":"bash","args":{"command":r#"adlc-next status --run "$RUN""#}}),
    );
    assert_eq!(reply["decision"], "deny", "{reply}");
    let help = support::handle(
        &engine,
        &json!({"op":"tool-before","session":"s-1","tool":"bash","args":{"command":r#"adlc-next help "$X""#}}),
    );
    assert_eq!(help["decision"], "allow", "{help}");
}

#[test]
fn guarded_setting_names_are_allowed_only_in_proven_reads() {
    let mut model = Model::new("owner-confirm-guard").with_personal_settings();
    assert_eq!(
        model.one(Call::send_with("start", json!({"request":"Add a note"})))["ok"],
        true
    );
    let settings = model.repo.join(".git/personal/settings.json");
    let cases = [
        ("git diff | grep planReview.team".to_string(), "allow"),
        (
            "gh issue list --search approval.express".to_string(),
            "allow",
        ),
        (
            "gh issue list --search approval.express --web".to_string(),
            "deny",
        ),
        (
            "gh issue list --search approval.express && adlc-next settings set approval.express true"
                .to_string(),
            "deny",
        ),
        (
            format!("echo approval.express > {}", settings.display()),
            "deny",
        ),
        ("eval 'echo approval.express'".to_string(), "deny"),
        ("sh -c 'echo approval.express'".to_string(), "deny"),
        ("xargs echo approval.express".to_string(), "deny"),
        ("env echo approval.express".to_string(), "deny"),
        (
            "echo $(adlc-next settings set approval.express true)".to_string(),
            "deny",
        ),
        ("grep approval.express $F".to_string(), "deny"),
        ("git grep -Oecho approval.express".to_string(), "deny"),
        ("git diff --stat | grep planReview.team".to_string(), "deny"),
        (
            "git diff --ext-diff | grep planReview.team".to_string(),
            "deny",
        ),
        (
            "git -c diff.external=other diff | grep planReview.team".to_string(),
            "deny",
        ),
        (
            "git diff --output=out | grep planReview.team".to_string(),
            "deny",
        ),
    ];
    for (command, expected) in cases {
        let reply = model.one(Call::send_with(
            "tool-before",
            json!({"tool":"bash","args":{"command":command}}),
        ));
        assert_eq!(reply["decision"], expected, "{command}: {reply}");
    }
}
