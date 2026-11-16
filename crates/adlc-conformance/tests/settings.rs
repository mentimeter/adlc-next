//! Settings work without a repository; only the core supplies the questions.
use adlc_conformance::{core, fixture::Scratch};
use serde_json::Value;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

#[test]
fn personal_settings_questions_and_round_trip() {
    let Some(bin) = core::bin_or_skip("personal_settings_questions_and_round_trip") else {
        return;
    };
    let scratch =
        Scratch::new(&std::env::temp_dir().join("opencode"), "personal-settings").unwrap();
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
    assert_eq!(reply["settings"].as_array().unwrap().len(), 2);
    assert_eq!(reply["settings"][1]["key"], "worktree.mode");
    assert_eq!(reply["settings"][1]["current"], "reuse");
    assert_eq!(reply["settings"][1]["source"], "default");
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
    assert_eq!(
        run(&["settings", "set", "worktree.mode", "new"])["unchanged"],
        true
    );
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
    let reply = run(&["settings"], false);
    assert!(reply["settings"][1]["lockedBy"].is_object());
    assert!(reply["questions"]["ask"].get("worktree.mode").is_none());
    assert_eq!(
        reply["questions"]["select"]["questions"][0]["options"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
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
    let output = core::isolated_command(&bin)
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", repo.0.join(".git/settings.json"))
        .arg("settings")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let settings: Value = serde_json::from_slice(&output.stdout).unwrap();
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
    let mut serve = core::Serve::start(&bin, &repo.0).unwrap();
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
    for option in options {
        let command = option["apply"]["command"].as_str().unwrap();
        let reply = ask(json!({"session":"owner","op":"tool-before","tool":"bash",
            "args":{"command":command}}));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
    #[cfg(windows)]
    {
        // The verbatim spelling names the same file, but is not the printed core path.
        let verbatim = format!("'\\\\?\\{}", exe.strip_prefix('\'').unwrap());
        let reply = ask(json!({"session":"owner","op":"tool-before","tool":"bash",
            "args":{"command":format!("{verbatim} settings set worktree.mode new")}}));
        assert_eq!(reply["decision"], "deny", "{verbatim}: {reply}");
    }
    for (session, parent, prefix, suffix, decision) in [
        ("owner", None, exe, "worktree.mode NEW", "allow"),
        ("owner", None, exe, "pullRequest.hold true", "deny"),
        (
            "free",
            None,
            exe,
            "pullRequest.hold 'HOLD PULL REQUEST'",
            "allow",
        ),
        ("child", Some("free"), exe, "worktree.mode new", "deny"),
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
