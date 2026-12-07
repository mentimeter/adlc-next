use crate::support;

use serde_json::json;
use support::model::{Call, Model};

#[test]
fn plan_refuses_invalid_test_settings_before_freezing() {
    assert_plan_refuses(
        json!({"command":5}),
        "wrong-type",
        "test.command",
        "nonempty",
    );
}

#[test]
fn plan_refuses_invalid_scoped_glob_before_freezing() {
    assert_plan_refuses(
        json!({"command":"node test","scopes":[{"paths":["x/**"],"command":"node --test x/*.test.ts"}]}),
        "scoped-glob",
        "test.scopes[0].command",
        "'*'",
    );
}

fn assert_plan_refuses(test: serde_json::Value, label: &str, field: &str, reason: &str) {
    let mut model = Model::builtin(label);
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let config = json!({"signing":{"mode":"unsigned"},"test":test}).to_string();
    std::fs::write(model.repo.join(".adlc/config.json"), &config).unwrap();
    assert!(adlc_packs::config::check_test_settings(&config).is_err());
    support::planning::commit(&model.repo, ".adlc/config.json");
    support::planning::write_plan(&model.repo, run);
    let reply = model.one(Call::send("done"));
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/runs/{run}/frozen.json"))
            .exists()
    );
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(message.contains(".adlc/config.json"), "{reply}");
    assert!(message.contains(field), "{reply}");
    assert!(message.contains(reason), "{reply}");
}

#[test]
fn plan_refuses_invalid_static_check_override_before_freezing() {
    let mut model = Model::builtin("static-check-glob");
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let config = json!({
        "signing":{"mode":"unsigned"},
        "test":{"command":"node test"},
        "staticChecks":{"rust/clippy":"cargo clippy *"}
    })
    .to_string();
    std::fs::write(model.repo.join(".adlc/config.json"), &config).unwrap();
    support::planning::commit(&model.repo, ".adlc/config.json");
    support::planning::write_plan(&model.repo, run);
    let reply = model.one(Call::send("done"));
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/runs/{run}/frozen.json"))
            .exists()
    );
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(message.contains(".adlc/config.json"), "{reply}");
    assert!(message.contains("staticChecks.rust/clippy"), "{reply}");
    assert!(message.contains("'*'"), "{reply}");
}
