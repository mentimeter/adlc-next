//! Contract 8: a listed command is available to the verifier through `tool-before`.

use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{fs, time::Duration};

#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

#[test]
fn review_listed_commands() {
    let Some(bin) = core::bin_or_skip("review_listed_commands") else {
        return;
    };
    let repo = fixture::Repo::new();
    fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    let command = "node --test test/a.test.js";
    let config =
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"node --test test/a.test.js"}}"#;
    repo.commit(".adlc/config.json", config);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut ask = |request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(10))
            .unwrap()
    };
    let started =
        ask(json!({"id":1,"op":"start","session":"owner","request":"Check a synthetic change"}));
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"));
    // Place this run at review without running the earlier steps or a model.
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("signals.json");
    let mut signals: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    signals["steps"] = json!(["review"]);
    fs::write(path, signals.to_string()).unwrap();
    // The frozen record stores the SHA-256 of the exact fixture config above.
    fs::write(
        dir.join("frozen.json"),
        json!({"files":[{
            "path":".adlc/config.json",
            "sha256":"f5d8af8084141ba1a66d3beacca34fe6f15755026e7faaa32e75a7f6518b9cda"
        }]})
        .to_string(),
    )
    .unwrap();

    let mut check = |id, command: &str, expected| {
        let reply = ask(json!({
            "id":id, "op":"tool-before", "session":"verifier", "parentSession":"owner",
            "tool":"bash", "args":{"command":command}
        }));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["decision"], expected, "{reply}");
        if expected == "deny" {
            assert!(
                reply["reason"]
                    .as_str()
                    .unwrap()
                    .contains("Cannot find what this shell command writes"),
                "{reply}"
            );
            assert!(core::non_empty_str(&reply["next"]), "{reply}");
        }
    };
    check(2, command, "allow");
    check(3, &format!("{command} --eval x"), "deny");
    let new = "node --test test/b.test.js";
    fs::write(
        repo.0.join(".adlc/config.json"),
        config.replace(command, new),
    )
    .unwrap();
    check(4, new, "deny");
    check(5, command, "deny");
}
