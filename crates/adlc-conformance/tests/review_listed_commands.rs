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
    repo.commit(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"},"test":{"command":command}}).to_string(),
    );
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
    let path = repo
        .0
        .join(format!(".git/adlc-next/runs/{run}/signals.json"));
    let mut signals: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    signals["steps"] = json!(["review"]);
    fs::write(path, signals.to_string()).unwrap();

    for (id, command, expected) in [
        (2, command.to_string(), "allow"),
        (3, format!("{command} --eval x"), "deny"),
    ] {
        let reply = ask(json!({
            "id":id, "op":"tool-before", "session":"verifier", "parentSession":"owner",
            "tool":"bash", "args":{"command":command}
        }));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["decision"], expected, "{reply}");
        if expected == "deny" {
            assert!(core::non_empty_str(&reply["reason"]), "{reply}");
            assert!(core::non_empty_str(&reply["next"]), "{reply}");
        }
    }
}
