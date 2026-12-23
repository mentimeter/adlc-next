use crate::fixture;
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
    // The one list of personal keys, in listing order. A new setting adds its key here, and
    // the failure names the key that is missing or extra.
    let keys: Vec<&str> = settings
        .iter()
        .map(|setting| setting["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "pullRequest.hold",
            "worktree.mode",
            "owner.away",
            "planReview.team",
            "approval.express",
            "review.autofix",
            "mutation.mode",
            "pullRequest.draft",
            "pullRequest.issueComment",
            "pullRequest.artifacts",
            "planReview.diagram",
            "pullRequest.description",
            "pullRequest.titleRule",
            "pullRequest.descriptionRule",
            "commit.subjectRule",
            "branch.nameRule",
            "branch.prefix",
            "session.titleRule",
            "task.nameRule",
            "questions.level",
            "questions.agentAnswers",
            "notify.waiting",
            "humanGates.level",
        ]
    );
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

    // (name, origin, API, repository value, personal value, default, current, source)
    for (name, origin, api, repository, personal, default, current, source) in [
        ("no origin", None, None, None, None, "off", "off", "default"),
        (
            "no origin with API binding",
            None,
            Some("https://github.example.test/api/v3"),
            None,
            None,
            "off",
            "off",
            "default",
        ),
        (
            "GitHub HTTPS",
            Some("https://github.com/example/project.git"),
            None,
            None,
            None,
            "complex",
            "complex",
            "default",
        ),
        (
            "GitHub SSH",
            Some("git@github.com:example/project.git"),
            None,
            None,
            None,
            "complex",
            "complex",
            "default",
        ),
        (
            "rewritten origin",
            Some("shortcut:example/project.git"),
            None,
            None,
            None,
            "complex",
            "complex",
            "default",
        ),
        (
            "mismatched push",
            Some("https://github.com/example/project.git"),
            None,
            None,
            None,
            "off",
            "off",
            "default",
        ),
        (
            "local with API binding",
            Some("/example/project.git"),
            Some("https://github.example.test/api/v3"),
            None,
            None,
            "off",
            "off",
            "default",
        ),
        (
            "other host",
            Some("https://example.test/example/project.git"),
            None,
            None,
            None,
            "off",
            "off",
            "default",
        ),
        (
            "enterprise without API",
            Some("https://github.example.test/example/project.git"),
            None,
            None,
            None,
            "off",
            "off",
            "default",
        ),
        (
            "enterprise with API",
            Some("https://github.example.test/example/project.git"),
            Some("https://github.example.test/api/v3"),
            None,
            None,
            "complex",
            "complex",
            "default",
        ),
        (
            "enterprise with port and binding",
            Some("https://github.example.test:8443/example/project.git"),
            Some("https://github.example.test:8443/api/v3"),
            None,
            None,
            "complex",
            "complex",
            "default",
        ),
        (
            "repository override",
            Some("https://github.com/example/project.git"),
            None,
            Some("off"),
            None,
            "complex",
            "off",
            "repository",
        ),
        (
            "personal override",
            Some("https://github.com/example/project.git"),
            None,
            Some("every"),
            Some("off"),
            "complex",
            "off",
            "personal",
        ),
        (
            "explicit without remote",
            None,
            None,
            Some("most"),
            None,
            "off",
            "most",
            "repository",
        ),
    ] {
        let repo = fixture::Repo::new();
        if let Some(origin) = origin {
            fixture::git(&repo.0, &["remote", "add", "origin", origin]);
        }
        if name == "rewritten origin" {
            fixture::git(
                &repo.0,
                &["config", "url.https://github.com/.insteadOf", "shortcut:"],
            );
        }
        if name == "mismatched push" {
            fixture::git(
                &repo.0,
                &[
                    "remote",
                    "set-url",
                    "--push",
                    "origin",
                    "https://github.com/example/other.git",
                ],
            );
        }
        if let Some(level) = repository {
            config(&repo, json!({"pullRequest": {"artifacts": level}}));
        }
        let settings_path = repo.0.join(".git/personal/settings.json");
        if let Some(level) = personal {
            std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
            std::fs::write(
                &settings_path,
                json!({"pullRequest": {"artifacts": level}}).to_string(),
            )
            .unwrap();
        }
        let mut child = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"));
        child
            .current_dir(&repo.0)
            .env("ADLC_NEXT_SETTINGS", &settings_path)
            .env_remove("GITHUB_REPOSITORY")
            .arg("settings");
        if let Some(api) = api {
            child.env("GITHUB_API_URL", api);
        }
        if matches!(
            name,
            "no origin with API binding"
                | "local with API binding"
                | "enterprise with port and binding"
        ) {
            child.env("GITHUB_REPOSITORY", "example/project");
        }
        let output = child.output().unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        let listing: Value = serde_json::from_slice(&output.stdout).unwrap();
        let find = |key: &str| {
            listing["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["key"] == key)
                .unwrap()
        };
        let artifacts = find("pullRequest.artifacts");
        assert_eq!(artifacts["default"], default, "{name}");
        assert_eq!(artifacts["current"], current, "{name}");
        assert_eq!(artifacts["source"], source, "{name}");
        let options =
            listing["questions"]["ask"]["pullRequest.artifacts"]["questions"][0]["options"]
                .as_array()
                .unwrap();
        let index = ["off", "complex", "most", "every"]
            .iter()
            .position(|level| *level == current)
            .unwrap();
        assert!(
            options[index]["description"]
                .as_str()
                .unwrap()
                .ends_with(" (current)"),
            "{name}"
        );
        assert_eq!(find("planReview.diagram")["default"], "off", "{name}");
        assert_eq!(find("planReview.diagram")["current"], "off", "{name}");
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
            "pullRequest.issueComment",
            json!(false),
            "true",
            json!(true),
            "yes",
        ),
        (
            "pullRequest.artifacts",
            json!("off"),
            "complex",
            json!("complex"),
            "true",
        ),
        (
            "planReview.diagram",
            json!("off"),
            "most",
            json!("most"),
            "all",
        ),
        (
            "pullRequest.description",
            json!("keep"),
            "update",
            json!("update"),
            "rewrite",
        ),
        (
            "pullRequest.titleRule",
            json!(""),
            "Keep it short",
            json!("Keep it short"),
            "two\nlines",
        ),
        (
            "pullRequest.descriptionRule",
            json!(""),
            "Lead with the user",
            json!("Lead with the user"),
            too_long.as_str(),
        ),
        (
            "branch.nameRule",
            json!(""),
            max.as_str(),
            json!(max),
            too_long.as_str(),
        ),
        (
            "branch.prefix",
            json!("github"),
            "team/rafael",
            json!("team/rafael"),
            "adlc/x",
        ),
        (
            "session.titleRule",
            json!("{label}"),
            "{repo}: {label} — {request} ({run})",
            json!("{repo}: {label} — {request} ({run})"),
            "{step}",
        ),
        (
            "task.nameRule",
            json!("{label}"),
            "{repo}: {label}",
            json!("{repo}: {label}"),
            "{phase}",
        ),
        (
            "questions.level",
            json!("default"),
            "every-choice",
            json!("every-choice"),
            "sometimes",
        ),
        (
            "questions.agentAnswers",
            json!(true),
            "false",
            json!(false),
            "maybe",
        ),
        ("notify.waiting", json!(false), "true", json!(true), "yes"),
        (
            "review.autofix",
            json!("medium"),
            "low",
            json!("low"),
            "all",
        ),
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
            "pullRequest.titleRule"
                | "pullRequest.descriptionRule"
                | "branch.nameRule"
                | "session.titleRule"
                | "task.nameRule"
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
fn approval_policy_locks_hold_only_toward_the_stricter_value() {
    for (key, value, honoured) in [
        ("approval.express", false, true),
        ("approval.express", true, false),
        ("planReview.team", true, true),
        ("planReview.team", false, false),
    ] {
        check_approval_policy_lock(key, value, honoured);
    }
    for key in ["approval.express", "planReview.team"] {
        check_non_boolean_policy_lock(key);
    }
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
    repo.commit(
        ".adlc/config.json",
        r#"{"planReview":{"typo":true},"review":{"autofix":"high"}}"#,
    );
    let settings = repo.0.join(".git/settings.json");
    std::fs::write(
        &settings,
        r#"{"approval":{"express":"yes"},"planReview":false,"review":{"autofix":"medium"}}"#,
    )
    .unwrap();
    let outer = adlc_conformance::fixture::Scratch::temp("settings-eval");
    let eval_dir = outer.join("eval");
    std::fs::create_dir(&eval_dir).unwrap();
    let eval = eval_dir.canonicalize().unwrap().join("config.json");
    // Eval runs take the autofix level from their policy, not from personal or repository
    // settings.
    std::fs::write(
        &eval,
        r#"{"schema":"adlc.eval/1","review":{"autofix":"low"}}"#,
    )
    .unwrap();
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
    let git = adlc_core::git::discover(&repo.0).unwrap();
    let run = adlc_core::state::load(&git.common_dir, packet["run"].as_str().unwrap()).unwrap();
    assert_eq!(run.review_autofix, Some(adlc_review::config::Autofix::Low));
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

/// Contract §12, "Personal settings", and §6, "Mutation: off": `mutation.mode` lists the
/// personal value, and `inherit` names the repository's value that it takes.
#[test]
fn mutation_mode_lists_inherit_with_the_repository_value() {
    // (name, repository mode, personal mode, current, source, note)
    for (name, base, personal, current, source, note) in [
        ("no setting", None, None, "inherit", "default", None),
        (
            "repository on",
            Some(json!("on")),
            None,
            "inherit",
            "default",
            Some("Inherit uses mutation.mode on from .adlc/config.json."),
        ),
        (
            "personal inherit",
            Some(json!("off")),
            Some("inherit"),
            "inherit",
            "personal",
            Some("Inherit uses mutation.mode off from .adlc/config.json."),
        ),
        (
            "personal off over repository on",
            Some(json!("on")),
            Some("off"),
            "off",
            "personal",
            None,
        ),
    ] {
        let repo = fixture::Repo::new();
        if let Some(mode) = base {
            config(&repo, json!({"mutation":{"mode":mode}}));
        }
        if let Some(mode) = personal {
            let (code, reply) = command(&repo, &["settings", "set", "mutation.mode", mode]);
            assert_eq!(code, 0, "{name}: {reply}");
        }
        let (code, listing) = command(&repo, &["settings"]);
        assert_eq!(code, 0, "{name}: {listing}");
        let entry = setting(&listing, "mutation.mode");
        assert_eq!(
            (&entry["current"], &entry["source"], entry["note"].as_str()),
            (&json!(current), &json!(source), note),
            "{name}"
        );
    }
    // An invalid repository value refuses, naming the key and its fix.
    let repo = fixture::Repo::new();
    config(&repo, json!({"mutation":{"mode":"sometimes"}}));
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(
        (code, &reply["refusal"]["code"]),
        (1, &json!("config")),
        "{reply}"
    );
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("mutation.mode") && message.contains("\"off\" or \"on\""),
        "{reply}"
    );
}

/// Contract §12, "Personal settings", and §6, "Review: rounds": `review.autofix` takes the
/// personal value over the run base's default and names its source. A run keeps the level
/// that it started with.
#[test]
fn review_autofix_prefers_personal_over_repository_and_stays_fixed_for_a_run() {
    // (name, run base level, personal level, level and source that settings shows)
    for (name, base, personal, shown, source) in [
        ("no setting", None, None, "medium", "default"),
        ("repository default", Some("low"), None, "low", "repository"),
        (
            "personal over repository",
            Some("low"),
            Some("high"),
            "high",
            "personal",
        ),
        ("personal only", None, Some("low"), "low", "personal"),
    ] {
        let repo = fixture::Repo::new();
        if let Some(level) = base {
            std::fs::create_dir(repo.0.join(".adlc")).unwrap();
            repo.commit(
                ".adlc/config.json",
                &json!({"review":{"autofix":level}}).to_string(),
            );
        }
        if let Some(level) = personal {
            let (code, reply) = command(&repo, &["settings", "set", "review.autofix", level]);
            assert_eq!(code, 0, "{name}: {reply}");
        }
        let (code, listing) = command(&repo, &["settings"]);
        assert_eq!(code, 0, "{name}: {listing}");
        let entry = setting(&listing, "review.autofix");
        assert_eq!(
            (&entry["current"], &entry["source"]),
            (&json!(shown), &json!(source)),
            "{name}"
        );
        let (code, packet) = command(&repo, &["start", "Export rows"]);
        assert_eq!(code, 0, "{name}: {packet}");
        let git = adlc_core::git::discover(&repo.0).unwrap();
        let run = packet["run"].as_str().unwrap();
        let level = || {
            adlc_core::state::load(&git.common_dir, run)
                .unwrap()
                .review_autofix
                .map(|level| level.as_str())
        };
        assert_eq!(level(), Some(shown), "{name}");
        // A later change of either setting does not change the run.
        let other = if shown == "high" { "low" } else { "high" };
        config(&repo, json!({"review":{"autofix":other}}));
        let (code, reply) = command(&repo, &["settings", "set", "review.autofix", other]);
        assert_eq!(code, 0, "{name}: {reply}");
        assert_eq!(level(), Some(shown), "{name}");
    }
    // An invalid value refuses, naming the key and its fix.
    let repo = fixture::Repo::new();
    config(&repo, json!({"review":{"autofix":"all"}}));
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(
        (code, &reply["refusal"]["code"]),
        (1, &json!("config")),
        "{reply}"
    );
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("review.autofix") && message.contains("high, medium or low"),
        "{reply}"
    );
    repo.commit(".adlc/config.json", r#"{"review":{"autofix":"all"}}"#);
    let (code, reply) = command(&repo, &["start", "Export rows"]);
    assert_eq!(
        (code, &reply["refusal"]["code"]),
        (1, &json!("config")),
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("review.autofix"),
        "{reply}"
    );
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"review":{"autofix":"all"}}"#).unwrap();
    let (code, reply) = command(&repo, &["settings"]);
    assert_eq!(
        (code, &reply["refusal"]["code"]),
        (1, &json!("settings-invalid")),
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("review.autofix"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("high, medium or low for review.autofix"),
        "{reply}"
    );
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
fn open_run_may_change_owner_away() {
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
    assert_eq!(reply["decision"], "allow", "{reply}");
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
fn agents_may_change_approval_settings_in_and_outside_a_run() {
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
        for (key, answer) in [
            ("approval.express", "true"),
            ("approval.express", "'Off'"),
            ("planReview.team", "false"),
            ("planReview.team", "'Team review'"),
            ("approval.expres's'", "true"),
        ] {
            let shell = format!("'{exe}' settings set {key} {answer}");
            let reply = engine.handle(&json!({
                "op":"tool-before","session":"cli","tool":"bash","args":{"command":shell},
            }));
            assert_eq!(reply["decision"], "allow", "{open}: {shell}: {reply}");
        }
    }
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
            adlc_conformance::test_env::git()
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
fn a_stored_ask_description_reads_as_unset() {
    let dir = adlc_conformance::fixture::Scratch::temp("settings-test");
    let path = dir.join("settings.json");
    std::fs::write(&path, r#"{"pullRequest":{"description":"ask"}}"#).unwrap();
    assert_eq!(
        Settings::read(&path).unwrap().pull_request_description,
        None
    );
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
    for gate in [
        "planApproval.owner-decision",
        "planApproval.changed-tests",
        "planApproval.outside-states",
    ] {
        assert!(
            gates["gates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["gate"] == gate),
            "{gate}: {gates}"
        );
    }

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
    for gate in [
        "planApproval.owner-decision",
        "planApproval.changed-tests",
        "planApproval.outside-states",
    ] {
        assert_eq!(
            row(gate),
            json!({"gate":gate,"value":"policy","decider":"rules","source":"repository"})
        );
    }
    assert_eq!(row("waiver")["value"], "grant");
    assert!(rows.iter().all(|row| row["gate"] != "refreeze"), "{reply}");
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
