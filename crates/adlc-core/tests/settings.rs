#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;
mod support;
use adlc_core::settings::Settings;
use serde_json::{Value, json};

fn command(repo: &fixture::Repo, args: &[&str]) -> (i32, Value) {
    command_with_settings(repo, args, &repo.0.join(".git/personal/settings.json"))
}

fn command_with_settings(
    repo: &fixture::Repo,
    args: &[&str],
    path: &std::path::Path,
) -> (i32, Value) {
    let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", path)
        .args(args)
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}")),
    )
}
fn config(repo: &fixture::Repo, value: Value) {
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(repo.0.join(".adlc/config.json"), value.to_string()).unwrap();
}
#[test]
fn settings_lists_all_defaults_and_matching_questions() {
    let repo = fixture::Repo::new();
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let settings = reply["settings"].as_array().unwrap();
    assert_eq!(settings.len(), 12);
    assert_eq!(settings[0]["key"], "pullRequest.hold");
    assert_eq!(settings[0]["current"], false);
    assert_eq!(settings[1]["key"], "worktree.mode");
    assert_eq!(settings[1]["current"], "reuse");
    assert_eq!(settings[2]["key"], "owner.away");
    assert_eq!(settings[2]["current"], "off");
    assert_eq!(settings[3]["key"], "planReview.team");
    assert_eq!(settings[3]["current"], false);
    assert_eq!(settings[4]["key"], "approval.express");
    assert_eq!(settings[4]["current"], false);
    assert_eq!(
        reply["questions"]["select"]["questions"][0]["multiple"],
        true
    );
    let mut labels = std::collections::BTreeSet::new();
    for setting in settings {
        assert_eq!(setting["source"], "default");
        assert!(setting.get("note").is_none());
        let key = setting["key"].as_str().unwrap();
        let question = &reply["questions"]["ask"][key]["questions"][0];
        assert!(question["question"].is_string());
        assert!(labels.insert(setting["title"].as_str().unwrap()));
        assert_eq!(
            question["options"].as_array().unwrap().len(),
            setting["options"].as_array().unwrap().len()
        );
    }
}

#[test]
fn new_personal_settings_round_trip_and_refuse_invalid_values() {
    let repo = fixture::Repo::new();
    let (_, initial) = command(&repo, &["settings"]);
    let too_long = "é".repeat(201);
    let max = "é".repeat(200);
    for (key, default, input, expected, invalid) in [
        (
            "pullRequest.draft",
            json!(false),
            "true",
            json!(true),
            "yes",
        ),
        (
            "pullRequest.titleRule",
            json!(""),
            "Keep it short",
            json!("Keep it short"),
            "two\nlines",
        ),
        (
            "branch.nameRule",
            json!(""),
            max.as_str(),
            json!(max),
            too_long.as_str(),
        ),
        (
            "session.titleRule",
            json!("{label}"),
            "{repo}: {label} — {request} ({run})",
            json!("{repo}: {label} — {request} ({run})"),
            "{step}",
        ),
        (
            "questions.level",
            json!("default"),
            "every-choice",
            json!("every-choice"),
            "sometimes",
        ),
        ("notify.waiting", json!(false), "true", json!(true), "yes"),
    ] {
        let find = |listing: &Value| {
            listing["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|setting| setting["key"] == key)
                .unwrap()
                .clone()
        };
        let entry = find(&initial);
        assert_eq!(entry["default"], default, "{key}");
        assert_eq!(entry["current"], default, "{key}");
        let text = matches!(
            key,
            "pullRequest.titleRule" | "branch.nameRule" | "session.titleRule"
        );
        if text {
            assert_eq!(entry["options"], json!([]));
            assert_eq!(
                entry["apply"]["args"],
                json!(["settings", "set", key, "<text>"])
            );
            let question = &initial["questions"]["ask"][key]["questions"][0];
            assert_eq!(question["options"], json!([]));
            assert!(question.get("multiple").is_none());
        }
        let (code, result) = command(&repo, &["settings", "set", key, input]);
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["to"], expected);
        let (code, result) = command(&repo, &["settings", "set", key, invalid]);
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["refusal"]["code"], "setting-value", "{result}");
        let (_, listing) = command(&repo, &["settings"]);
        assert_eq!(find(&listing)["current"], expected);
        assert_eq!(find(&listing)["source"], "personal");
        if text {
            assert_eq!(
                command(&repo, &["settings", "set", key, "\u{7f}"]).1["refusal"]["code"],
                "setting-value"
            );
            assert_eq!(command(&repo, &["settings", "set", key, ""]).1["to"], "");
            assert_eq!(find(&command(&repo, &["settings"]).1)["current"], "");
        }
    }
}

#[test]
fn invalid_session_title_rules_list_the_supported_placeholders() {
    let repo = fixture::Repo::new();
    let (_, set) = command(&repo, &["settings", "set", "session.titleRule", "{step}"]);
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, r#"{"session":{"titleRule":"{step}"}}"#).unwrap();
    let (_, read) = command(&repo, &["settings"]);
    for (reply, code) in [(set, "setting-value"), (read, "settings-invalid")] {
        assert_eq!(reply["refusal"]["code"], code, "{reply}");
        let next = reply["refusal"]["next"].as_str().unwrap();
        for placeholder in ["{label}", "{request}", "{repo}", "{run}"] {
            assert!(next.contains(placeholder), "{next}");
        }
    }
}

#[test]
fn approval_settings_read_repository_team_but_only_personal_express() {
    let repo = fixture::Repo::new();
    config(
        &repo,
        json!({"planReview":{"team":true,"reviewers":["sample-org", "reader2"]},"approval":{"express":true},"policy":".adlc/policy.json"}),
    );
    std::fs::write(
        repo.0.join(".adlc/policy.json"),
        r#"{"lock":{"approval.express":true,"planReview.team":false}}"#,
    )
    .unwrap();
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["settings"][3]["current"], true);
    assert_eq!(reply["settings"][3]["source"], "repository");
    assert_eq!(reply["settings"][4]["current"], false);
    assert_eq!(reply["settings"][4]["source"], "default");
    for (key, label) in [("planReview.team", "Off"), ("approval.express", "Express")] {
        let (code, reply) = command(&repo, &["settings", "set", key, label]);
        assert_eq!(code, 0, "{reply}");
        let (_, reply) = command(&repo, &["settings", "set", key, "sometimes"]);
        assert_eq!(reply["refusal"]["code"], "setting-value");
    }
    let (_, reply) = command(&repo, &["settings"]);
    assert_eq!(reply["settings"][3]["current"], false);
    assert_eq!(reply["settings"][3]["source"], "personal");
    assert_eq!(reply["settings"][4]["current"], true);
    assert_eq!(reply["settings"][4]["source"], "personal");
}

#[test]
fn ignored_policy_locks_on_approval_settings_carry_a_note() {
    let repo = fixture::Repo::new();
    config(
        &repo,
        json!({"policy":".adlc/policy.json","planReview":{"team":true}}),
    );
    let path = policy_path(&repo);
    std::fs::write(
        &path,
        r#"{"lock":{"approval.express":true,"planReview.team":false}}"#,
    )
    .unwrap();
    for (key, label) in [("planReview.team", "Off"), ("approval.express", "Express")] {
        let (code, reply) = command(&repo, &["settings", "set", key, label]);
        assert_eq!(code, 0, "{reply}");
    }
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    for (key, locked_value) in [("planReview.team", false), ("approval.express", true)] {
        assert_eq!(
            setting(&reply, key)["note"],
            ignored_lock_note(&path, key, locked_value)
        );
    }
}

fn policy_path(repo: &fixture::Repo) -> std::path::PathBuf {
    adlc_core::git::discover(&repo.0)
        .unwrap()
        .top
        .join(".adlc/policy.json")
}

fn policy_lock(repo: &fixture::Repo, key: &str, value: Value) -> std::path::PathBuf {
    config(repo, json!({"policy":".adlc/policy.json"}));
    let path = policy_path(repo);
    std::fs::write(&path, json!({"lock":{key:value}}).to_string()).unwrap();
    path
}

fn ignored_lock_note(path: &std::path::Path, key: &str, value: bool) -> String {
    format!(
        "Organisation policy at {} locks {key} to {value}, which is ignored because a policy can lock this setting only to {}.",
        path.display(),
        !value
    )
}

fn setting<'a>(reply: &'a Value, key: &str) -> &'a Value {
    reply["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == key)
        .unwrap()
}

fn assert_approval_questions(reply: &Value, key: &str, labels: &[&str]) {
    let options = reply["questions"]["select"]["questions"][0]["options"]
        .as_array()
        .unwrap();
    assert_eq!(
        options
            .iter()
            .any(|option| option["label"] == setting(reply, key)["title"]),
        !labels.is_empty(),
        "{reply}"
    );
    let ask = &reply["questions"]["ask"];
    if labels.is_empty() {
        assert!(ask.get(key).is_none(), "{reply}");
    } else {
        let options = ask[key]["questions"][0]["options"].as_array().unwrap();
        let actual: Vec<_> = options
            .iter()
            .map(|option| option["label"].as_str().unwrap())
            .collect();
        assert_eq!(actual, labels);
    }
}

fn check_approval_policy_lock(key: &str, value: bool, honoured: bool) {
    let repo = fixture::Repo::new();
    let path = policy_lock(&repo, key, json!(value));
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let entry = setting(&reply, key);
    assert_eq!(entry["current"], honoured && value);
    if honoured {
        assert_eq!(entry["source"], "organisation");
        assert_eq!(
            entry["lockedBy"],
            json!({"level":"organisation","file":path})
        );
        if !value {
            assert!(entry.get("note").is_none());
        } else {
            assert_eq!(
                entry["note"],
                format!(
                    "Runs read planReview.team from your personal settings at {} and from .adlc/config.json, which leave it off; set it to true to match the organisation policy at {}.",
                    repo.0.join(".git/personal/settings.json").display(),
                    path.display(),
                )
            );
        }
    } else {
        assert_eq!(entry["source"], "default");
        assert!(entry["lockedBy"].is_null());
        assert_eq!(entry["note"], ignored_lock_note(&path, key, value));
    }
    assert!(
        reply["settings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["key"] != key)
            .all(|entry| entry.get("note").is_none())
    );
    let on_label = if key == "planReview.team" {
        "Team review"
    } else {
        "Express"
    };
    let labels: &[&str] = match (honoured, value) {
        (true, true) => &[on_label],
        (true, false) => &[],
        (false, _) => &["Off", on_label],
    };
    assert_approval_questions(&reply, key, labels);

    let answer = value.to_string();
    let (code, reply) = command(&repo, &["settings", "set", key, &answer]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["to"], value);
    let personal = repo.0.join(".git/personal/settings.json");
    let written = std::fs::read(&personal).unwrap();
    let (section, field) = key.split_once('.').unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&written).unwrap()[section][field],
        value
    );
    let (code, reply) = command(&repo, &["settings", "set", key, &answer]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["unchanged"], true);
    assert_eq!(std::fs::read(&personal).unwrap(), written);

    let (code, reply) = command(&repo, &["settings", "set", key, &(!value).to_string()]);
    if honoured {
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "setting-locked");
        assert_eq!(std::fs::read(&personal).unwrap(), written);
    } else {
        assert_eq!(code, 0, "{reply}");
        assert_eq!(reply["to"], !value);
    }
}

fn assert_conflicting_question(reply: &Value, key: &str, current_label: &str) {
    let select = reply["questions"]["select"]["questions"][0]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["label"] == setting(reply, key)["title"])
        .unwrap();
    assert_eq!(select["description"], format!("Now: {current_label}"));
    let options = reply["questions"]["ask"][key]["questions"][0]["options"]
        .as_array()
        .unwrap();
    assert_eq!(options.len(), 1);
    assert!(
        !options[0]["description"]
            .as_str()
            .unwrap()
            .contains("(current)")
    );
}

#[test]
fn express_policy_lock_false_is_honoured() {
    check_approval_policy_lock("approval.express", false, true);
}

#[test]
fn express_policy_lock_true_is_ignored() {
    check_approval_policy_lock("approval.express", true, false);
}

#[test]
fn team_policy_lock_true_is_honoured() {
    check_approval_policy_lock("planReview.team", true, true);
}

#[test]
fn team_policy_lock_false_is_ignored() {
    check_approval_policy_lock("planReview.team", false, false);
}

#[test]
fn express_policy_lock_false_notes_personal_true_without_changing_it() {
    let repo = fixture::Repo::new();
    let (code, reply) = command(&repo, &["settings", "set", "approval.express", "true"]);
    assert_eq!(code, 0, "{reply}");
    let path = policy_lock(&repo, "approval.express", json!(false));
    let personal = repo.0.join(".git/personal/settings.json");
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let entry = setting(&reply, "approval.express");
    assert_eq!(
        entry["note"],
        format!(
            "Runs read approval.express from your personal settings at {}, which say true; set it to false to match the organisation policy at {}.",
            personal.display(),
            path.display(),
        )
    );
    assert_eq!(entry["current"], false);
    assert_eq!(entry["source"], "organisation");
    assert!(Settings::read(&personal).unwrap().approval_express);
}

#[test]
fn express_policy_lock_offers_correction_only_while_personal_express_is_on() {
    let repo = fixture::Repo::new();
    let key = "approval.express";
    assert_eq!(command(&repo, &["settings", "set", key, "true"]).0, 0);
    policy_lock(&repo, key, json!(false));
    let (_, reply) = command(&repo, &["settings"]);
    assert_approval_questions(&reply, key, &["Off"]);
    assert_conflicting_question(&reply, key, "Express");
    let (code, reply) = command(&repo, &["settings", "set", key, "Off"]);
    assert_eq!(code, 0, "{reply}");
    let personal = repo.0.join(".git/personal/settings.json");
    assert!(!Settings::read(&personal).unwrap().approval_express);
    let (_, reply) = command(&repo, &["settings"]);
    assert_approval_questions(&reply, key, &[]);
    assert!(setting(&reply, key).get("note").is_none());
}

#[test]
fn team_policy_lock_notes_conflict_and_allows_correction() {
    let repo = fixture::Repo::new();
    let key = "planReview.team";
    assert_eq!(command(&repo, &["settings", "set", key, "false"]).0, 0);
    let path = policy_lock(&repo, key, json!(true));
    let personal = repo.0.join(".git/personal/settings.json");
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let entry = setting(&reply, key);
    assert_eq!(
        entry["note"],
        format!(
            "Runs read planReview.team from your personal settings at {} and from .adlc/config.json, which leave it off; set it to true to match the organisation policy at {}.",
            personal.display(),
            path.display(),
        )
    );
    assert!(!Settings::read(&personal).unwrap().plan_review_team);
    assert_approval_questions(&reply, key, &["Team review"]);
    assert_conflicting_question(&reply, key, "Off");

    let (code, reply) = command(&repo, &["settings", "set", key, "Team review"]);
    assert_eq!(code, 0, "{reply}");
    assert!(Settings::read(&personal).unwrap().plan_review_team);
    let (_, reply) = command(&repo, &["settings"]);
    assert_approval_questions(&reply, key, &[]);
    assert!(setting(&reply, key).get("note").is_none());
}

#[test]
fn team_policy_lock_needs_no_correction_when_repository_team_is_on() {
    let repo = fixture::Repo::new();
    let key = "planReview.team";
    assert_eq!(command(&repo, &["settings", "set", key, "false"]).0, 0);
    policy_lock(&repo, key, json!(true));
    config(
        &repo,
        json!({"policy":".adlc/policy.json","planReview":{"team":true}}),
    );
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    assert_approval_questions(&reply, key, &[]);
    assert!(setting(&reply, key).get("note").is_none());
}

#[test]
fn team_policy_lock_note_without_a_personal_path() {
    let repo = fixture::Repo::new();
    let key = "planReview.team";
    let path = policy_lock(&repo, key, json!(true));
    let (code, reply) = command_with_settings(&repo, &["settings"], std::path::Path::new(""));
    assert_eq!(code, 0, "{reply}");
    assert_eq!(
        setting(&reply, key)["note"],
        format!(
            "Runs read planReview.team from your personal settings and from .adlc/config.json, which leave it off; set it to true to match the organisation policy at {}.",
            path.display(),
        )
    );
}

#[test]
fn express_policy_lock_true_keeps_personal_false() {
    let repo = fixture::Repo::new();
    let (code, reply) = command(&repo, &["settings", "set", "approval.express", "false"]);
    assert_eq!(code, 0, "{reply}");
    let path = policy_lock(&repo, "approval.express", json!(true));
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let entry = setting(&reply, "approval.express");
    assert_eq!(entry["current"], false);
    assert_eq!(entry["source"], "personal");
    assert_eq!(
        entry["note"],
        ignored_lock_note(&path, "approval.express", true)
    );
}

fn check_non_boolean_policy_lock(key: &str) {
    let repo = fixture::Repo::new();
    let path = policy_lock(&repo, key, json!("true"));
    let (code, reply) = command(&repo, &["settings", "set", key, "sometimes"]);
    assert_eq!(code, 1, "{reply}");
    assert_eq!(reply["refusal"]["code"], "setting-value");
    for args in [&["settings"][..], &["settings", "set", key, "true"]] {
        let (code, reply) = command(&repo, args);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "settings-invalid");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.contains(key) && next.contains(path.to_str().unwrap()));
    }
}

#[test]
fn express_policy_lock_requires_boolean() {
    check_non_boolean_policy_lock("approval.express");
}

#[test]
fn team_policy_lock_requires_boolean() {
    check_non_boolean_policy_lock("planReview.team");
}

#[test]
fn approval_settings_require_personal_booleans() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for (text, key) in [
        (r#"{"approval":{"express":"Express"}}"#, "approval.express"),
        (
            r#"{"planReview":{"team":"Team review"}}"#,
            "planReview.team",
        ),
        (
            r#"{"approval":{"express":false,"express":true}}"#,
            "express",
        ),
        (r#"{"planReview":{"team":false,"team":true}}"#, "team"),
    ] {
        std::fs::write(&path, text).unwrap();
        let error = Settings::read(&path).unwrap_err();
        assert_eq!(error.code, "settings-invalid");
        assert!(error.message.contains(key), "{error:?}");
    }
}

#[test]
fn eval_ignores_the_personal_approval_keys_and_repository_review_section() {
    let repo = fixture::Repo::new();
    std::fs::create_dir(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", r#"{"planReview":{"typo":true}}"#);
    let settings = repo.0.join(".git/settings.json");
    std::fs::write(
        &settings,
        r#"{"approval":{"express":"yes"},"planReview":false}"#,
    )
    .unwrap();
    let outer = adlc_conformance::fixture::Scratch::temp("settings-eval");
    let eval_dir = outer.join("eval");
    std::fs::create_dir(&eval_dir).unwrap();
    let eval = eval_dir.canonicalize().unwrap().join("config.json");
    std::fs::write(&eval, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env("ADLC_NEXT_EVAL", &eval)
        .env("ADLC_NEXT_SETTINGS", &settings)
        .args(["start", "Export rows"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let packet: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(packet["step"], "plan", "{packet}");
    assert_eq!(packet["eval"], true);
}

#[test]
fn invalid_repository_plan_review_names_the_key_and_fix() {
    let repo = fixture::Repo::new();
    for (review, key) in [
        (json!(false), "planReview"),
        (json!({"team":"yes"}), "planReview.team"),
        (json!({"typo":true}), "planReview.typo"),
        (json!({"reviewers":"reader"}), "planReview.reviewers"),
        (json!({"reviewers":[false]}), "planReview.reviewers"),
        (json!({"reviewers":["one", "ONE"]}), "planReview.reviewers"),
        (json!({"reviewers":["one--two"]}), "planReview.reviewers"),
        (json!({"reviewers":["-one"]}), "planReview.reviewers"),
        (json!({"reviewers":["one-"]}), "planReview.reviewers"),
        (json!({"reviewers":["o_ne"]}), "planReview.reviewers"),
        (
            json!({"reviewers":["x".repeat(40)]}),
            "planReview.reviewers",
        ),
        (
            json!({"reviewers":(0..16).map(|n| format!("reader{n}")).collect::<Vec<_>>()}),
            "planReview.reviewers",
        ),
    ] {
        config(&repo, json!({"planReview": review}));
        let (code, reply) = command(&repo, &["settings"]);
        assert_ne!(code, 0, "{reply}");
        assert_eq!(reply["refusal"]["code"], "config");
        assert!(reply["refusal"]["message"].as_str().unwrap().contains(key));
        assert!(
            reply["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains(".adlc/config.json")
        );
    }
}

#[test]
fn team_review_combines_personal_choice_and_only_the_run_base() {
    for base_team in [false, true] {
        let repo = fixture::Repo::new();
        std::fs::create_dir(repo.0.join(".adlc")).unwrap();
        repo.commit(
            ".adlc/config.json",
            &json!({"planReview":{"team":base_team,"reviewers":["base-reader"]}}).to_string(),
        );
        let (code, packet) = command(&repo, &["start", "Export rows"]);
        assert_eq!(code, 0, "{packet}");
        config(
            &repo,
            json!({"planReview":{"team":!base_team,"reviewers":["other-reader"]}}),
        );
        let git = adlc_core::git::discover(&repo.0).unwrap();
        let mut run =
            adlc_core::state::load(&git.common_dir, packet["run"].as_str().unwrap()).unwrap();
        for personal_team in [false, true] {
            let settings = Settings {
                plan_review_team: personal_team,
                ..Settings::default()
            };
            let review = settings.team_review(&git, &run).unwrap();
            assert_eq!(review.team, base_team || personal_team);
            assert_eq!(review.reviewers, ["base-reader"]);
        }
        run.eval = true;
        let settings = Settings {
            plan_review_team: true,
            ..Settings::default()
        };
        assert_eq!(
            settings.team_review(&git, &run).unwrap(),
            Default::default()
        );
    }
}

#[test]
fn owner_away_is_a_personal_setting() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    config(&repo, json!({"owner":{"away":"5m"}}));
    let (_, listed) = command(&repo, &["settings"]);
    assert_eq!(listed["settings"][2]["current"], "off");
    for setting in ["off", "5m", "10m", "30m", "1h"] {
        let (code, result) = command(&repo, &["settings", "set", "owner.away", setting]);
        assert_eq!(code, 0, "{result}");
        assert_eq!(Settings::read(&path).unwrap().owner_away, setting);
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["owner"]["away"], setting);
    }
    for value in [
        json!({"owner":{"away":"2m"}}),
        json!({"owner":{"away":true}}),
    ] {
        std::fs::write(&path, value.to_string()).unwrap();
        assert_eq!(Settings::read(&path).unwrap_err().code, "settings-invalid");
    }
}

#[test]
fn open_run_cannot_change_owner_away() {
    use adlc_core::{engine::Engine, steps};
    let repo = fixture::Repo::new();
    let engine = Engine::new(repo.0.clone(), steps::stubs());
    assert_eq!(
        engine.handle(&json!({"op":"start","session":"s","request":"Synthetic change"}))["ok"],
        true
    );
    let command = format!(
        "'{}' settings set owner.away 10m",
        std::env::current_exe().unwrap().display()
    );
    let reply = engine.handle(
        &json!({"op":"tool-before","session":"s","tool":"bash","args":{"command":command}}),
    );
    assert_eq!(reply["decision"], "deny");
    assert!(reply["reason"].as_str().unwrap().contains("owner.away"));
}
#[test]
fn sources_and_organisation_lock() {
    let repo = fixture::Repo::new();
    config(&repo, json!({"worktree":{"mode":"new"}}));
    let (_, reply) = command(&repo, &["settings"]);
    assert_eq!(reply["settings"][1]["source"], "repository");
    assert_eq!(reply["settings"][1]["current"], "new");
    assert_eq!(
        command(&repo, &["settings", "set", "worktree.mode", "ask"]).0,
        0
    );
    let (_, reply) = command(&repo, &["settings"]);
    assert_eq!(reply["settings"][1]["source"], "personal");
    assert_eq!(reply["settings"][1]["current"], "ask");
    config(
        &repo,
        json!({"policy":".adlc/policy.json","worktree":{"mode":"new"}}),
    );
    std::fs::write(
        repo.0.join(".adlc/policy.json"),
        r#"{"lock":{"worktree.mode":"off"}}"#,
    )
    .unwrap();
    let (_, reply) = command(&repo, &["settings"]);
    assert_eq!(reply["settings"][1]["source"], "organisation");
    assert_eq!(reply["settings"][1]["current"], "off");
    assert!(reply["questions"]["ask"].get("worktree.mode").is_none());
    let options = reply["questions"]["select"]["questions"][0]["options"]
        .as_array()
        .unwrap();
    assert_eq!(
        options.len(),
        reply["settings"].as_array().unwrap().len() - 1
    );
    assert!(
        options
            .iter()
            .all(|option| option["label"] != reply["settings"][1]["title"])
    );
    for value in ["reuse", "off"] {
        let (code, reply) = command(&repo, &["settings", "set", "worktree.mode", value]);
        assert_eq!(code, 1);
        assert_eq!(reply["refusal"]["code"], "setting-locked");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.contains("organisation") && next.contains(".adlc/policy.json"));
    }
}
#[test]
fn set_keeps_unknown_keys_and_order_and_accepts_labels() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{"z":{"b":2,"a":1},"worktree":{"z":3,"mode":"new","a":4},"a":0}"#,
    )
    .unwrap();
    let (_, listed) = command(&repo, &["settings"]);
    let label = listed["settings"][1]["options"][0]["label"]
        .as_str()
        .unwrap()
        .to_uppercase();
    let (code, reply) = command(&repo, &["settings", "set", "worktree.mode", &label]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["from"], "new");
    assert_eq!(reply["to"], "reuse");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.find("\"z\"").unwrap() < text.find("\"worktree\"").unwrap());
    assert!(text.find("\"b\"").unwrap() < text.find("\"a\"").unwrap());
    let section = text.split("\"worktree\"").nth(1).unwrap();
    assert!(section.find("\"z\"").unwrap() < section.find("\"mode\"").unwrap());
    assert!(section.find("\"mode\"").unwrap() < section.find("\"a\"").unwrap());
    let before = std::fs::read(&path).unwrap();
    let (_, reply) = command(&repo, &["settings", "set", "worktree.mode", "reuse"]);
    assert_eq!(reply["unchanged"], true);
    assert_eq!(std::fs::read(path).unwrap(), before);
}
#[test]
fn settings_refusals_name_the_fix() {
    let repo = fixture::Repo::new();
    for (key, value, code, expected) in [
        (
            "missing",
            "x",
            "setting-unknown",
            vec!["pullRequest.hold", "worktree.mode"],
        ),
        (
            "worktree.mode",
            "x",
            "setting-value",
            vec!["reuse", "new", "ask", "off"],
        ),
    ] {
        let (status, reply) = command(&repo, &["settings", "set", key, value]);
        assert_eq!(status, 1);
        assert_eq!(reply["refusal"]["code"], code);
        for word in expected {
            assert!(reply["refusal"]["next"].as_str().unwrap().contains(word));
        }
    }
    config(&repo, json!({"worktree":{"mode":"invalid"}}));
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 1);
    assert_eq!(reply["refusal"]["code"], "settings-invalid");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("worktree.mode") && next.contains(".adlc/config.json"));
}
#[test]
fn personal_invalid_worktree_mode_names_path_and_key() {
    invalid(r#"{"worktree":{"mode":"invalid"}}"#);
}
#[test]
fn empty_override_refuses_writing() {
    let repo = fixture::Repo::new();
    let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", "")
        .args(["settings", "set", "worktree.mode", "new"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["refusal"]["code"], "settings-invalid");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Unset ADLC_NEXT_SETTINGS")
    );
}
#[test]
fn relative_override_refuses_writing() {
    let repo = fixture::Repo::new();
    for relative in ["settings.json", "./personal/settings.json"] {
        let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
            .current_dir(&repo.0)
            .env("ADLC_NEXT_SETTINGS", relative)
            .args(["settings", "set", "worktree.mode", "new"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["refusal"]["code"], "settings-invalid", "{reply}");
        assert!(
            reply["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("absolute file path"),
            "{reply}"
        );
        assert!(!repo.0.join(relative).exists(), "{relative}");
    }
}
#[test]
fn missing_file_uses_defaults() {
    assert_eq!(
        Settings::read(std::path::Path::new("/nonexistent/adlc-settings.json"))
            .unwrap()
            .worktree_mode,
        adlc_core::settings::WorktreeMode::Reuse
    );
    assert!(
        !Settings::read(std::path::Path::new("/nonexistent/adlc-settings.json"))
            .unwrap()
            .pull_request_hold
    );
}

#[test]
fn agents_can_only_strengthen_approval_settings() {
    let exe = std::env::current_exe().unwrap();
    let exe = exe.display();
    for open in [false, true] {
        let repo = fixture::Repo::new();
        let engine = adlc_core::engine::Engine::new(repo.0.clone(), adlc_core::steps::stubs());
        if open {
            assert_eq!(
                engine.handle(&json!({"op":"start","session":"cli","request":"Export rows"}))["ok"],
                true
            );
        }
        for (key, answer, resolved, allowed) in [
            ("approval.express", "true", "true", false),
            ("approval.express", "'Express'", "true", false),
            ("approval.express", "false", "false", true),
            ("approval.express", "'Off'", "false", true),
            ("planReview.team", "false", "false", false),
            ("planReview.team", "'Off'", "false", false),
            ("planReview.team", "true", "true", true),
            ("planReview.team", "'Team review'", "true", true),
        ] {
            let shell = format!("'{exe}' settings set {key} {answer}");
            let reply = engine.handle(&json!({
                "op":"tool-before","session":"cli","tool":"bash","args":{"command":shell},
            }));
            assert_eq!(
                reply["decision"],
                if allowed { "allow" } else { "deny" },
                "{shell}: {reply}"
            );
            if !allowed {
                let terminal = format!("adlc-next settings set {key} {resolved}");
                assert!(
                    reply["next"].as_str().unwrap().contains(&terminal),
                    "{reply}"
                );
            }
        }
        for key in ["approval.express", "planReview.team"] {
            let shell = format!("'{exe}' settings set {key} unknown");
            let reply = engine.handle(&json!({
                "op":"tool-before","session":"cli","tool":"bash","args":{"command":shell},
            }));
            assert_eq!(reply["decision"], "deny", "{reply}");
            assert!(
                reply["next"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("adlc-next settings set {key}")),
                "{reply}"
            );
        }
    }
}

#[test]
fn approval_settings_guard_checks_shell_words() {
    let exe = std::env::current_exe().unwrap();
    for open in [false, true] {
        let repo = fixture::Repo::new();
        let engine = adlc_core::engine::Engine::new(repo.0.clone(), adlc_core::steps::stubs());
        if open {
            assert_eq!(
                engine.handle(&json!({"op":"start","session":"cli","request":"Export rows"}))["ok"],
                true
            );
        }
        for (command, decision) in [
            ("approval.expres's' true", "deny"),
            (r#""approval"."express" 'Express'"#, "deny"),
            ("planReview.'team' false", "deny"),
            ("approval.expres's' false", "allow"),
            ("planReview.'team' 'Team review'", "allow"),
        ] {
            let command = format!("'{}' settings set {command}", exe.display());
            let reply = engine.handle(&json!({
                "op":"tool-before","session":"cli","tool":"bash","args":{"command":command},
            }));
            assert_eq!(reply["decision"], decision, "{command}: {reply}");
        }
        let command = format!(
            "true && command '{}' settings set approval.'express' true",
            exe.display()
        );
        let reply = engine.handle(&json!({
            "op":"tool-before","session":"cli","tool":"bash","args":{"command":command},
        }));
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    }
}

#[test]
fn agents_cannot_write_the_personal_settings_file() {
    use support::model::{Call, Model};

    let mut model = Model::new("guard-personal-settings").with_personal_settings();
    let file = model.repo.join(".git/personal/settings.json");
    let path = file.to_str().unwrap().replace('\\', "/");
    for open in [false, true] {
        if open {
            assert_eq!(
                model.one(Call::send_with("start", json!({"request":"Export rows"})))["ok"],
                true
            );
        }
        for (tool, args) in [
            (
                "write",
                json!({"filePath":path,"content":r#"{"approval":{"express":true}}"#}),
            ),
            (
                "edit",
                json!({"filePath":path,"oldString":"false","newString":"true"}),
            ),
            (
                "bash",
                json!({"command":format!("printf %s '{{}}' > '{path}'")}),
            ),
            ("bash", json!({"command":format!("touch '{path}'")})),
            (
                "bash",
                json!({"command":format!("fixture-command > '{path}'")}),
            ),
            (
                "bash",
                json!({"command":"cd .git && touch personal/settings.json"}),
            ),
        ] {
            let reply = model.one(Call::send_with(
                "tool-before",
                json!({"tool":tool,"args":args}),
            ));
            assert_eq!(reply["decision"], "deny", "{tool}: {reply}");
            assert!(
                reply["reason"]
                    .as_str()
                    .unwrap()
                    .contains("personal settings"),
                "{reply}"
            );
        }
        let reply = model.one(Call::send_with(
            "tool-before",
            json!({"tool":"read","args":{"filePath":path}}),
        ));
        assert_eq!(reply["decision"], "allow", "{reply}");
    }
}

#[test]
fn agents_cannot_write_the_default_personal_settings_file() {
    use std::{io::Write, process::Stdio};

    let repo = fixture::Repo::new();
    let other = fixture::Repo::new();
    let home = other.0.join("home");
    let file = home.join(".config/adlc/settings.json");
    let mut child = support::command()
        .current_dir(&repo.0)
        .env_remove("ADLC_NEXT_SETTINGS")
        .env(if cfg!(unix) { "HOME" } else { "USERPROFILE" }, home)
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({
            "id":"1","session":"cli","op":"tool-before","tool":"write",
            "args":{"filePath":file,"content":"{}"},
        })
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("personal settings"),
        "{reply}"
    );
}

#[test]
fn waiting_notification_settings_describe_when_notifications_arrive() {
    let (_, reply) = command(&fixture::Repo::new(), &["settings"]);
    let notify = reply["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|setting| setting["key"] == "notify.waiting")
        .unwrap();
    for text in [
        notify["meaning"].as_str().unwrap(),
        notify["options"][1]["description"].as_str().unwrap(),
    ] {
        assert!(
            text.contains("when the run starts waiting for you"),
            "{text}"
        );
        assert!(text.contains("when it finishes"), "{text}");
    }
}

#[test]
fn invalid_new_preferences_do_not_block_a_signal_driven_start() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/settings.json");
    std::fs::write(&path, r#"{"approval":{"express":"yes"}}"#).unwrap();
    let output = support::command()
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", &path)
        .args(["start", "Synthetic documentation"])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn personal_settings_are_validated_before_writing() {
    for text in [
        "[]",
        "{",
        r#"{"worktree":false}"#,
        r#"{"worktree":{"mode":true}}"#,
    ] {
        let repo = fixture::Repo::new();
        let path = repo.0.join(".git/personal/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        for args in [
            &["settings"][..],
            &["settings", "set", "pullRequest.hold", "true"],
        ] {
            let (code, reply) = command(&repo, args);
            assert_eq!(code, 1, "{reply}");
            assert_eq!(reply["refusal"]["code"], "settings-invalid");
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains(path.to_str().unwrap())
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}

#[test]
fn unreadable_settings_refuse_with_the_path() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(&path).unwrap();
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 1);
    assert_eq!(reply["refusal"]["code"], "settings-invalid");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains(path.to_str().unwrap())
    );
}

#[cfg(unix)]
#[test]
fn writes_keep_permissions_and_follow_regular_file_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(
        command(&repo, &["settings", "set", "pullRequest.hold", "true"]).0,
        0
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let target = path.with_file_name("target.json");
    std::fs::rename(&path, &target).unwrap();
    symlink(&target, &path).unwrap();
    assert_eq!(
        command(&repo, &["settings", "set", "pullRequest.hold", "false"]).0,
        0
    );
    assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
    assert!(!Settings::read(&target).unwrap().pull_request_hold);
}

#[test]
fn runs_ignore_working_tree_policy_and_repository_settings() {
    let repo = fixture::Repo::new();
    config(
        &repo,
        json!({"policy":".adlc/absent.json", "worktree":{"mode":"invalid"}}),
    );
    for args in [
        &["add", ".adlc/config.json"][..],
        &["commit", "-qm", "Synthetic settings"],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&repo.0)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let (code, reply) = command(&repo, &["start", "Synthetic documentation"]);
    assert_eq!(code, 0, "{reply}");
}

#[test]
fn explicit_personal_choices_are_written_even_when_effective_values_match() {
    let repo = fixture::Repo::new();
    config(&repo, json!({"worktree":{"mode":"new"}}));
    for (key, value) in [
        ("worktree.mode", "new"),
        ("pullRequest.hold", "false"),
        ("owner.away", "off"),
        ("planReview.team", "false"),
        ("approval.express", "false"),
        ("pullRequest.draft", "false"),
        ("pullRequest.titleRule", ""),
        ("branch.nameRule", ""),
        ("session.titleRule", "{label}"),
        ("questions.level", "default"),
        ("notify.waiting", "false"),
        ("humanGates.level", "off"),
    ] {
        let (code, reply) = command(&repo, &["settings", "set", key, value]);
        assert_eq!(code, 0, "{reply}");
        assert_ne!(reply["unchanged"], true, "{reply}");
    }
    let (_, reply) = command(&repo, &["settings"]);
    assert!(
        reply["settings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["source"] == "personal")
    );
}

#[test]
fn duplicate_keys_refuse_reads_and_writes_without_changing_bytes() {
    for (text, key) in [
        (
            r#"{"worktree":{"mode":"new"},"worktree":{"mode":"off"}}"#,
            "worktree",
        ),
        (r#"{"worktree":{"mode":"new","mode":"off"}}"#, "mode"),
    ] {
        let repo = fixture::Repo::new();
        let path = repo.0.join(".git/personal/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        assert!(Settings::read(&path).is_err());
        for args in [
            &["settings"][..],
            &["settings", "set", "worktree.mode", "ask"],
        ] {
            let (code, reply) = command(&repo, args);
            assert_eq!(code, 1, "{reply}");
            assert_eq!(reply["refusal"]["code"], "settings-invalid");
            assert!(reply["refusal"]["next"].as_str().unwrap().contains(key));
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains(path.to_str().unwrap())
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}

#[test]
fn missing_policy_names_the_recovery() {
    let repo = fixture::Repo::new();
    config(&repo, json!({"policy":".adlc/absent.json"}));
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 1);
    let refusal = reply["refusal"].to_string();
    for word in [
        "does not exist",
        ".adlc/config.json",
        "Create",
        "remove",
        "policy",
    ] {
        assert!(refusal.contains(word), "{refusal}");
    }
}

#[cfg(unix)]
#[test]
fn policy_symlinks_and_parent_directory_escapes_refuse() {
    use std::os::unix::fs::symlink;
    let repo = fixture::Repo::new();
    config(&repo, json!({"policy":".adlc/policy.json"}));
    let target = repo.0.join(".git/policy.json");
    std::fs::write(&target, "{}").unwrap();
    symlink(&target, repo.0.join(".adlc/policy.json")).unwrap();
    assert_eq!(command(&repo, &["settings"]).0, 1);
    let outside = fixture::Repo::new();
    std::fs::write(outside.0.join("policy.json"), "{}").unwrap();
    symlink(&outside.0, repo.0.join(".adlc/external")).unwrap();
    config(&repo, json!({"policy":".adlc/external/policy.json"}));
    assert_eq!(command(&repo, &["settings"]).0, 1);
}

#[cfg(unix)]
#[test]
fn dangling_and_non_file_personal_symlinks_refuse_without_replacing_link() {
    use std::os::unix::fs::symlink;
    for target in ["absent.json", "."] {
        let repo = fixture::Repo::new();
        let path = repo.0.join(".git/personal/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(target, &path).unwrap();
        let (code, reply) = command(&repo, &["settings", "set", "worktree.mode", "new"]);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "settings-invalid");
        assert!(std::fs::symlink_metadata(path).unwrap().is_symlink());
    }
}

#[test]
fn options_supply_exact_value_based_apply_commands() {
    let repo = fixture::Repo::new();
    let (_, reply) = command(&repo, &["settings"]);
    for setting in reply["settings"].as_array().unwrap() {
        for option in setting["options"].as_array().unwrap() {
            let value = option["value"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| option["value"].to_string());
            let apply = &option["apply"];
            assert_eq!(
                apply["args"],
                json!(["settings", "set", setting["key"], value])
            );
            assert!(
                apply["command"]
                    .as_str()
                    .unwrap()
                    .contains(env!("CARGO_BIN_EXE_adlc-next"))
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn default_personal_path_symlink_writes_the_target() {
    use std::os::unix::fs::symlink;
    let repo = fixture::Repo::new();
    let home = repo.0.join(".git/home");
    let path = home.join(".config/adlc/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let target = repo.0.join(".git/target.json");
    std::fs::write(&target, "{}").unwrap();
    symlink(&target, &path).unwrap();
    let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env_remove("ADLC_NEXT_SETTINGS")
        .env("HOME", &home)
        .args(["settings", "set", "worktree.mode", "new"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(std::fs::symlink_metadata(path).unwrap().is_symlink());
    assert_eq!(
        Settings::read(&target).unwrap().worktree_mode,
        adlc_core::settings::WorktreeMode::New
    );
}

#[test]
fn untouched_values_keep_raw_bytes_including_unknown_lock_member() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let raw = r#"{ "z" : [1,  2], "a" : 1e2 }"#;
    std::fs::write(&path, format!(r#"{{"unknown":{raw},"lock":false}}"#)).unwrap();
    let (code, reply) = command(&repo, &["settings", "set", "worktree.mode", "new"]);
    assert_eq!(code, 0, "{reply}");
    assert!(std::fs::read_to_string(path).unwrap().contains(raw));
}

#[test]
fn policy_paths_and_locks_are_validated() {
    let repo = fixture::Repo::new();
    for policy in ["", "../policy.json", "/policy.json", "a:b", "a\\b"] {
        config(&repo, json!({"policy":policy}));
        let (code, reply) = command(&repo, &["settings"]);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "settings-invalid");
        assert!(
            reply["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("policy")
        );
    }
    config(&repo, json!({"policy":".adlc/policy.json"}));
    for policy in [
        json!({"lock":[]}),
        json!({"lock":{"worktree.mode":"invalid"}}),
    ] {
        std::fs::write(repo.0.join(".adlc/policy.json"), policy.to_string()).unwrap();
        let (code, reply) = command(&repo, &["settings"]);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "settings-invalid");
    }
}
#[test]
fn empty_override_uses_defaults() {
    assert!(
        !Settings::from_paths(Some(std::ffi::OsString::new()), None)
            .unwrap()
            .pull_request_hold
    );
}
fn invalid(text: &str) {
    let dir = adlc_conformance::fixture::Scratch::temp("settings-test");
    let path = dir.join("settings.json");
    std::fs::write(&path, text).unwrap();
    let error = Settings::read(&path).unwrap_err();
    assert_eq!(error.code, "settings-invalid");
    assert!(error.next.contains("pullRequest.hold"));
    assert!(error.next.contains(path.to_str().unwrap()));
}
#[test]
fn invalid_json() {
    invalid("{");
}
#[test]
fn non_boolean_hold() {
    invalid(r#"{"pullRequest":{"hold":"yes"}}"#);
}

#[test]
fn bad_settings_refuse_start_with_the_path_and_key() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/settings.json");
    std::fs::write(&path, r#"{"pullRequest":{"hold":1}}"#).unwrap();
    let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", &path)
        .args(["start", "Synthetic documentation"])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["refusal"]["code"], "settings-invalid", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("pullRequest.hold")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains(path.to_str().unwrap())
    );
}

#[test]
fn settings_shows_the_effective_human_gate_table() {
    let repo = fixture::Repo::new();
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let gates = &reply["humanGates"];
    assert_eq!(gates["configured"], false, "{reply}");
    assert_eq!(gates["level"], "strict");
    assert_eq!(gates["levelSource"], "default");
    assert!(
        gates["gates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["value"] == "person" && row["decider"] == "person"),
        "{gates}"
    );

    config(
        &repo,
        json!({"humanGates": {"level": "standard", "gates": {"waiver": "grant"}}}),
    );
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(code, 0, "{reply}");
    let rows = reply["humanGates"]["gates"].as_array().unwrap().clone();
    let row = |gate: &str| rows.iter().find(|row| row["gate"] == gate).unwrap().clone();
    assert_eq!(reply["humanGates"]["level"], "standard");
    assert_eq!(
        row("planApproval.unclear-request"),
        json!({"gate":"planApproval.unclear-request","value":"policy","decider":"rules","source":"repository"})
    );
    assert_eq!(row("waiver")["value"], "grant");
    assert_eq!(row("refreeze")["source"], "default");
    assert_eq!(row("policyChange")["source"], "fixed");

    config(&repo, json!({"humanGates": {"grantKey": []}}));
    let (_, reply) = command(&repo, &["settings"]);
    assert_eq!(reply["refusal"]["code"], "config", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("unknown key humanGates.grantKey"),
        "{reply}"
    );
}
