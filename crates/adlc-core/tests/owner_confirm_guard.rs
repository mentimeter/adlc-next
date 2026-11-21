mod support;

use serde_json::json;
use support::model::{Call, Model};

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
