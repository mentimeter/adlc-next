//! Contract 8: a listed command is available to the verifier through `tool-before`.

use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
    check(2, command, "deny");
    let sha256 = adlc_evidence::lower_hex(&Sha256::digest(config.as_bytes()));
    fs::write(
        dir.join("frozen.json"),
        json!({"files":[{"path":".adlc/config.json","sha256":sha256}]}).to_string(),
    )
    .unwrap();
    check(3, command, "allow");
    check(4, &format!("{command} --eval x"), "deny");
    let new = "node --test test/b.test.js";
    fs::write(
        repo.0.join(".adlc/config.json"),
        config.replace(command, new),
    )
    .unwrap();
    check(5, new, "deny");
    check(6, command, "deny");
}

#[test]
fn test_first_lists_only_the_configured_cargo_wrapper() {
    let Some(bin) = core::bin_or_skip("test_first_cargo_wrapper") else {
        return;
    };
    let repo = fixture::Repo::new();
    fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    fs::create_dir_all(repo.0.join("tools")).unwrap();
    let cargo = repo.0.join("tools/cargo.exe");
    fixture::write_executable(&cargo, "#!/bin/sh\nexit 0\n", 0o755);
    repo.commit("tools/cargo.exe", "#!/bin/sh\nexit 0\n");
    let config = json!({
        "signing":{"mode":"unsigned"},
        "test":{"command":format!("'{}' test --offline", cargo.display())}
    })
    .to_string();
    repo.commit(".adlc/config.json", &config);
    let wrapper = repo.0.join("cargo-wrapper");
    let wrapper = wrapper.to_string_lossy().into_owned();
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_CARGO_TEST_WRAPPER", &wrapper),
        ],
    )
    .unwrap();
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
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("signals.json");
    let mut signals: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    signals["steps"] = json!(["test-first"]);
    fs::write(path, signals.to_string()).unwrap();

    let command = format!("'{wrapper}' '{}' test --offline", cargo.display());
    let direct = format!("'{}' test --offline", cargo.display());
    let direct_extra = format!("{direct} --workspace");
    let direct_chained = format!("{direct} && true");
    let direct_piped = format!("{direct} | cat");
    let direct_alias = "cargo --config alias.t='test' t --offline";
    let wrong_wrapper = format!(
        "'{}' '{}' test --offline",
        repo.0.join("other-wrapper").display(),
        cargo.display()
    );
    let altered = format!("{command} --workspace");
    let chained = format!("{command} && true");
    for (id, candidate, expected) in [
        (2, command.as_str(), "allow"),
        (3, wrong_wrapper.as_str(), "deny"),
        (4, altered.as_str(), "deny"),
        (5, chained.as_str(), "deny"),
        (6, direct.as_str(), "deny"),
        (7, direct_extra.as_str(), "deny"),
        (8, direct_chained.as_str(), "deny"),
        (9, direct_piped.as_str(), "deny"),
        (10, direct_alias, "deny"),
    ] {
        let reply = ask(json!({
            "id":id, "op":"tool-before", "session":"builder", "parentSession":"owner",
            "tool":"bash", "args":{"command":candidate}
        }));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["decision"], expected, "{candidate}: {reply}");
        if expected == "deny" {
            assert!(core::non_empty_str(&reply["next"]), "{reply}");
        }
    }
}
