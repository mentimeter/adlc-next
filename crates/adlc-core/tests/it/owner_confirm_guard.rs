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
fn a_guarded_setting_name_refuses_only_in_a_settings_change() {
    let mut model = Model::new("owner-confirm-guard").with_personal_settings();
    assert_eq!(
        model.one(Call::send_with("start", json!({"request":"Add a note"})))["ok"],
        true
    );
    let settings = model.repo.join(".git/personal/settings.json");
    let decide = |model: &mut Model, command: &str| {
        model.one(Call::send_with(
            "tool-before",
            json!({"tool":"bash","args":{"command":command}}),
        ))
    };
    // A key named as data does not change the decision: the open step decides the command
    // as it decides the same command with another word there (#1588).
    for command in [
        "git diff | grep planReview.team",
        "gh issue list --search approval.express",
        "gh issue list --search approval.express --web",
        "eval 'echo approval.express'",
        "sh -c 'echo approval.express'",
        "xargs echo approval.express",
        "env echo approval.express",
        "grep approval.express $F",
        "git grep -Oecho approval.express",
        "git diff --stat | grep planReview.team",
        "git diff --ext-diff | grep planReview.team",
        "git -c diff.external=other diff | grep planReview.team",
        "git diff --output=out | grep planReview.team",
    ] {
        let named = decide(&mut model, command);
        let plain = command
            .replace("approval.express", "some.word")
            .replace("planReview.team", "some.word");
        let other = decide(&mut model, &plain);
        assert_eq!(
            named["decision"], other["decision"],
            "{command}: {named} / {other}"
        );
        assert_eq!(
            named["reason"], other["reason"],
            "{command}: {named} / {other}"
        );
    }
    // A real settings change, or a write to the settings file, keeps its refusal in a run.
    for (command, reason) in [
        (
            "gh issue list --search approval.express && adlc-next settings set approval.express true"
                .to_string(),
            "Only the owner can",
        ),
        (
            "echo $(adlc-next settings set approval.express true)".to_string(),
            "Only the owner can",
        ),
        (
            format!("echo approval.express > {}", settings.display()),
            "Agents must not write the personal settings file",
        ),
    ] {
        let reply = decide(&mut model, &command);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"].as_str().unwrap().starts_with(reason),
            "{command}: {reply}"
        );
    }
}
