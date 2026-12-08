//! Settings work without a repository; only the core supplies the questions.
use crate::fixture;
use adlc_conformance::{core, fixture::Scratch};
use serde_json::Value;

#[test]
fn personal_settings_questions_and_round_trip() {
    let Some(bin) = core::bin_or_skip("personal_settings_questions_and_round_trip") else {
        return;
    };
    // scratch: allow: only the base; the Scratch removes its own folder.
    let scratch = Scratch::under(&std::env::temp_dir().join("opencode"), "personal-settings");
    let file = scratch.path.join("personal/settings.json");
    let run = |args: &[&str]| {
        let output = core::isolated_command(&bin)
            .current_dir(&scratch.path)
            .env("ADLC_NEXT_SETTINGS", &file)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let reply = run(&["settings"]);
    assert_eq!(reply["settings"].as_array().unwrap().len(), 12);
    assert_eq!(reply["settings"][1]["key"], "worktree.mode");
    assert_eq!(reply["settings"][1]["current"], "reuse");
    assert_eq!(reply["settings"][1]["source"], "default");
    assert_eq!(reply["settings"][2]["key"], "owner.away");
    assert_eq!(reply["settings"][2]["current"], "off");
    assert_eq!(reply["settings"][3]["key"], "planReview.team");
    assert_eq!(reply["settings"][3]["current"], false);
    assert_eq!(reply["settings"][4]["key"], "approval.express");
    assert_eq!(reply["settings"][4]["current"], false);
    let title = |reply: &Value| {
        reply["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|setting| setting["key"] == "session.titleRule")
            .unwrap()
            .clone()
    };
    assert_eq!(title(&reply)["current"], "{label}");
    assert_eq!(title(&reply)["source"], "default");
    let help = reply["questions"]["ask"]["session.titleRule"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(
        help.contains("{label}") && help.contains("turns off"),
        "{help}"
    );
    assert_eq!(
        reply["questions"]["select"]["questions"][0]["multiple"],
        true
    );
    for setting in reply["settings"].as_array().unwrap() {
        let key = setting["key"].as_str().unwrap();
        assert!(reply["questions"]["ask"][key]["questions"][0]["options"].is_array());
        for option in setting["options"].as_array().unwrap() {
            let apply = &option["apply"];
            assert_eq!(apply["args"][0], "settings");
            assert_eq!(apply["args"][1], "set");
            assert_eq!(apply["args"][2], key);
            assert!(
                apply["command"]
                    .as_str()
                    .unwrap()
                    .contains(" settings set ")
            );
        }
    }
    assert_eq!(
        run(&["settings", "set", "worktree.mode", "NEW"])["to"],
        "new"
    );
    assert_eq!(run(&["settings"])["settings"][1]["source"], "personal");
    assert_eq!(run(&["settings", "set", "owner.away", "10m"])["to"], "10m");
    assert_eq!(run(&["settings"])["settings"][2]["source"], "personal");
    assert_eq!(
        run(&["settings", "set", "planReview.team", "true"])["to"],
        true
    );
    assert_eq!(
        run(&["settings", "set", "approval.express", "true"])["to"],
        true
    );
    assert_eq!(
        run(&["settings", "set", "worktree.mode", "new"])["unchanged"],
        true
    );
    let off = run(&["settings", "set", "session.titleRule", ""]);
    assert_eq!(off["from"], "{label}");
    assert_eq!(off["to"], "");
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["session"]["titleRule"], "");
    let listed = title(&run(&["settings"]));
    assert_eq!(listed["current"], "");
    assert_eq!(listed["source"], "personal");
}

#[test]
fn settings_refusal_codes_and_locked_questions() {
    let Some(bin) = core::bin_or_skip("settings_refusal_codes_and_locked_questions") else {
        return;
    };
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/settings.json");
    let run = |args: &[&str], empty: bool| {
        let output = core::isolated_command(&bin)
            .current_dir(&repo.0)
            .env(
                "ADLC_NEXT_SETTINGS",
                if empty {
                    std::path::Path::new("")
                } else {
                    &path
                },
            )
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    for (key, value, code, empty) in [
        ("absent", "new", "setting-unknown", false),
        ("worktree.mode", "absent", "setting-value", false),
        ("worktree.mode", "new", "settings-invalid", true),
    ] {
        let reply = run(&["settings", "set", key, value], empty);
        assert!(core::is_refusal(&reply), "{reply}");
        assert_eq!(reply["refusal"]["code"], code);
        assert_eq!(reply["refusal"]["audience"], "owner", "{reply}");
    }
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"policy":".adlc/policy.json"}"#,
    )
    .unwrap();
    std::fs::write(
        repo.0.join(".adlc/policy.json"),
        r#"{"lock":{"worktree.mode":"off"}}"#,
    )
    .unwrap();
    let reply = run(&["settings", "set", "worktree.mode", "new"], false);
    assert!(core::is_refusal(&reply));
    assert_eq!(reply["refusal"]["code"], "setting-locked");
    assert_eq!(reply["refusal"]["audience"], "owner", "{reply}");
    let reply = run(&["settings"], false);
    assert!(reply["settings"][1]["lockedBy"].is_object());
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
}

#[test]
fn every_setting_locked_leaves_out_the_selection() {
    let Some(bin) = core::bin_or_skip("every_setting_locked_leaves_out_the_selection") else {
        return;
    };
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/settings.json");
    let run = |args: &[&str]| {
        let output = core::isolated_command(&bin)
            .current_dir(&repo.0)
            .env("ADLC_NEXT_SETTINGS", &path)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    // A team review lock to true matches a personal true, so it needs no correction.
    run(&["settings", "set", "planReview.team", "true"]);
    let listing = run(&["settings"]);
    let mut lock = serde_json::Map::new();
    for setting in listing["settings"].as_array().unwrap() {
        lock.insert(
            setting["key"].as_str().unwrap().into(),
            setting["current"].clone(),
        );
    }
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"policy":".adlc/policy.json"}"#,
    )
    .unwrap();
    std::fs::write(
        repo.0.join(".adlc/policy.json"),
        serde_json::json!({"lock":lock}).to_string(),
    )
    .unwrap();
    let reply = run(&["settings"]);
    for setting in reply["settings"].as_array().unwrap() {
        assert!(setting["lockedBy"].is_object(), "{setting}");
    }
    assert!(reply["questions"].get("select").is_none(), "{reply}");
    assert_eq!(reply["questions"]["ask"], serde_json::json!({}), "{reply}");
}

#[test]
fn approval_policy_locks_are_visible_through_the_cli() {
    let Some(bin) = core::bin_or_skip("approval_policy_locks_are_visible_through_the_cli") else {
        return;
    };
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/settings.json");
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"policy":".adlc/policy.json"}"#,
    )
    .unwrap();
    std::fs::write(
        repo.0.join(".adlc/policy.json"),
        r#"{"lock":{"approval.express":false,"planReview.team":false}}"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = core::isolated_command(&bin)
            .current_dir(&repo.0)
            .env("ADLC_NEXT_SETTINGS", &path)
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let reply = run(&["settings"]);
    assert_eq!(reply["ok"], true, "{reply}");
    let find = |key: &str| {
        reply["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|setting| setting["key"] == key)
            .unwrap()
    };
    let express = find("approval.express");
    assert_eq!(express["current"], false);
    assert_eq!(express["lockedBy"]["level"], "organisation");
    assert!(
        std::path::Path::new(express["lockedBy"]["file"].as_str().unwrap())
            .ends_with(std::path::Path::new(".adlc/policy.json"))
    );
    let team = find("planReview.team");
    assert!(team["lockedBy"].is_null());
    assert!(team["note"].as_str().unwrap().contains("ignored"));
    let options = reply["questions"]["select"]["questions"][0]["options"]
        .as_array()
        .unwrap();
    assert!(
        options
            .iter()
            .all(|option| option["label"] != express["title"])
    );
    assert!(
        options
            .iter()
            .any(|option| option["label"] == team["title"])
    );
    assert!(reply["questions"]["ask"].get("approval.express").is_none());
    assert!(reply["questions"]["ask"].get("planReview.team").is_some());
    let refused = run(&["settings", "set", "approval.express", "true"]);
    assert!(core::is_refusal(&refused), "{refused}");
    assert_eq!(refused["refusal"]["code"], "setting-locked");
    let accepted = run(&["settings", "set", "approval.express", "false"]);
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(accepted["to"], false);
}

#[test]
fn settings_guard_uses_exact_core_path_and_session_run_boundaries() {
    use serde_json::json;
    use std::time::Duration;
    let Some(bin) =
        core::bin_or_skip("settings_guard_uses_exact_core_path_and_session_run_boundaries")
    else {
        return;
    };
    let repo = fixture::Repo::new();
    let file = repo.0.join(".git/settings.json");
    #[cfg(unix)]
    let pinned = {
        let folder = repo.0.join(".git/installed core");
        std::fs::create_dir(&folder).unwrap();
        let pinned = folder.join("adlc-next");
        std::os::unix::fs::symlink(std::fs::canonicalize(&bin).unwrap(), &pinned).unwrap();
        pinned
    };
    #[cfg(not(unix))]
    let pinned = bin.clone();
    let mut serve = core::Serve::start_with_env(
        &pinned,
        &repo.0,
        &[("ADLC_NEXT_SETTINGS", file.to_str().unwrap())],
    )
    .unwrap();
    let mut id = 0;
    let mut ask = |mut request: Value| {
        id += 1;
        request["id"] = json!(id);
        serve
            .ask(&request.to_string(), Duration::from_secs(10))
            .unwrap()
    };
    let listing = core::isolated_command(&pinned)
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", &file)
        .arg("settings")
        .output()
        .unwrap();
    assert!(listing.status.success(), "{listing:?}");
    let settings: Value = serde_json::from_slice(&listing.stdout).unwrap();
    let options = settings["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|setting| setting["key"] == "worktree.mode")
        .unwrap()["options"]
        .as_array()
        .unwrap();
    let exe = options[0]["apply"]["command"]
        .as_str()
        .unwrap()
        .split_once(" settings set ")
        .unwrap()
        .0;
    // The core leaves safe paths bare; otherwise it single-quotes them and escapes apostrophes.
    let unquoted = if let Some(quoted) = exe.strip_prefix('\'') {
        quoted.strip_suffix('\'').unwrap().replace("'\\''", "'")
    } else {
        exe.to_owned()
    };
    assert!(
        std::path::Path::new(&unquoted).is_absolute(),
        "printed core path must be absolute: {exe}"
    );
    assert_eq!(
        std::fs::canonicalize(&unquoted).unwrap(),
        std::fs::canonicalize(&bin).unwrap(),
        "printed core path must name the running binary: {exe}"
    );
    let quoted = format!("'{}'", unquoted.replace('\'', "'\\''"));
    let wrong = format!("'{}-other'", unquoted.replace('\'', "'\\''"));
    // A double-quoted path counts only when the shell cannot expand or escape inside it.
    let double = format!("\"{unquoted}\"");
    let plain_double = !unquoted.contains(['$', '`', '\\', '"']);
    let reply = ask(json!({"session":"owner","op":"start","request":"Synthetic change"}));
    assert_eq!(reply["ok"], true, "{reply}");
    let pinned = format!("'{}'", pinned.to_str().unwrap().replace('\'', "'\\''"));
    let listing = ask(json!({"session":"owner","op":"tool-before","tool":"bash",
        "args":{"command":format!("{pinned} settings")}}));
    assert_eq!(listing["decision"], "allow", "{listing}");
    for option in options {
        let command = option["apply"]["command"].as_str().unwrap();
        let reply = ask(json!({"session":"owner","op":"tool-before","tool":"bash",
            "args":{"command":command}}));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
    #[cfg(windows)]
    {
        // The verbatim spelling names the same file, but is not the printed core path.
        let verbatim = format!("'\\\\?\\{}'", unquoted.replace('\'', "'\\''"));
        let reply = ask(json!({"session":"owner","op":"tool-before","tool":"bash",
            "args":{"command":format!("{verbatim} settings set worktree.mode new")}}));
        assert_eq!(reply["decision"], "deny", "{verbatim}: {reply}");
    }
    for (session, parent, prefix, suffix, decision) in [
        ("owner", None, exe, "worktree.mode NEW", "allow"),
        ("owner", None, quoted.as_str(), "worktree.mode NEW", "allow"),
        ("owner", None, wrong.as_str(), "worktree.mode NEW", "deny"),
        (
            "owner",
            None,
            double.as_str(),
            "worktree.mode NEW",
            if plain_double { "allow" } else { "deny" },
        ),
        ("owner", None, exe, "pullRequest.hold true", "deny"),
        (
            "owner",
            None,
            exe,
            "pullRequest.titleRule 'Use short titles'",
            "deny",
        ),
        (
            "free",
            None,
            exe,
            "branch.nameRule 'a $word; `name`; owner.away'",
            "allow",
        ),
        (
            "free",
            None,
            exe,
            "session.titleRule 'It'\\''s {repo}'",
            "allow",
        ),
        // A session outside the run, and its child, may change any setting (#1588).
        ("child", Some("free"), exe, "branch.nameRule ''", "allow"),
        (
            "owner",
            None,
            exe,
            "branch.nameRule 'short'; touch src/lib.rs; 'rest'",
            "deny",
        ),
        ("free", None, exe, "owner.away 10m", "allow"),
        ("free", None, exe, "owner.away off", "allow"),
        (
            "free",
            None,
            exe,
            "pullRequest.hold 'HOLD PULL REQUEST'",
            "allow",
        ),
        ("child", Some("free"), exe, "worktree.mode new", "allow"),
        (
            "descendant",
            Some("owner"),
            exe,
            "pullRequest.hold true",
            "deny",
        ),
        ("owner", None, "adlc-next", "worktree.mode new", "deny"),
        (
            "owner",
            None,
            exe,
            "worktree.mode new; touch src/lib.rs",
            "deny",
        ),
    ] {
        let reply = ask(
            json!({"session":session,"parentSession":parent,"op":"tool-before","tool":"bash",
            "args":{"command":format!("{prefix} settings set {suffix}")}}),
        );
        assert_eq!(reply["decision"], decision, "{suffix}: {reply}");
    }
}

#[test]
fn a_core_inside_the_repository_gets_no_settings_allowance() {
    use serde_json::json;
    use std::time::Duration;
    let Some(bin) = core::bin_or_skip("a_core_inside_the_repository_gets_no_settings_allowance")
    else {
        return;
    };
    let repo = fixture::Repo::new();
    let file = repo.0.join(".git/settings.json");
    // A hard link or a copy, not a symlink: the running core's own path is
    // inside the repository. The test never writes into this file.
    let inside = repo.0.join(".git/build/adlc-next");
    std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
    adlc_conformance::fixture::link_or_copy(&bin, &inside).unwrap();
    let mut serve = core::Serve::start_with_env(
        &inside,
        &repo.0,
        &[("ADLC_NEXT_SETTINGS", file.to_str().unwrap())],
    )
    .unwrap();
    let mut id = 0;
    let mut ask = |mut request: Value| {
        id += 1;
        request["id"] = json!(id);
        serve
            .ask(&request.to_string(), Duration::from_secs(10))
            .unwrap()
    };
    let reply = ask(json!({"session":"owner","op":"start","request":"Synthetic change"}));
    assert_eq!(reply["ok"], true, "{reply}");
    let exe = std::fs::canonicalize(&inside).unwrap();
    let exe = format!("'{}'", exe.to_str().unwrap().replace('\'', "'\\''"));
    for suffix in ["worktree.mode new", "approval.express false"] {
        let command = format!("{exe} settings set {suffix}");
        let reply = ask(json!({"session":"owner","op":"tool-before","tool":"bash",
            "args":{"command":command}}));
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    }
}
