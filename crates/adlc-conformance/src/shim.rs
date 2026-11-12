//! Drive the installed-shape plugin context without a model.
use crate::core;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub fn run(test: &str, bin: &Path, cwd: &Path, actions: &[Value]) -> Option<Vec<Value>> {
    if Command::new("node").arg("--version").output().is_err() {
        assert!(std::env::var_os("CI").is_none(), "node is required in CI");
        core::say(&format!("skipped: node not found ({test})"));
        return None;
    }
    let driver = crate::vectors::repo_root().join("adapters/opencode/test/drive.mjs");
    let replies = core::run_jsonl_env(
        Path::new("node"),
        &[driver.to_str().unwrap()],
        Some(cwd),
        actions,
        Duration::from_secs(20),
        Some(("ADLC_NEXT_BIN", bin.as_os_str())),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    for (action, reply) in actions.iter().zip(&replies) {
        assert_eq!(action["id"], reply["id"]);
    }
    Some(replies.into_iter().map(|r| r["value"].clone()).collect())
}

pub fn binary_missing(cwd: &Path) {
    let cases = crate::vectors::load("adapter/binary-missing.jsonl").unwrap();
    let actions: Vec<_> = cases
        .iter()
        .map(|c| {
            let mut a = c.get("request").clone();
            a["id"] = c.get("id").clone();
            a
        })
        .collect();
    let Some(replies) = run(
        "adapter_binary_missing",
        &cwd.join("no-such-binary"),
        cwd,
        &actions,
    ) else {
        return;
    };
    for (case, reply) in cases.iter().zip(replies) {
        assert_eq!(
            reply["decision"],
            case.get("expect")["decision"],
            "{}: {reply}",
            case.id()
        );
        for text in case.get("expect")["messageIncludes"]
            .as_array()
            .into_iter()
            .flatten()
        {
            assert!(
                reply["message"]
                    .as_str()
                    .unwrap()
                    .contains(text.as_str().unwrap()),
                "{reply}"
            );
        }
    }
}
