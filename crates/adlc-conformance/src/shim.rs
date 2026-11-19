//! Drive the installed-shape plugin context without a model.
use crate::core;
use serde_json::Value;
use std::path::{Path, PathBuf};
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

/// Return the physical fixture path if no Git metadata can mask discovery.
pub fn outside_git(test: &str, path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().unwrap();
    for dir in path.ancestors() {
        let dot = dir.join(".git");
        match dot.symlink_metadata() {
            Ok(_) => {
                let message = format!(
                    "fixture needs a Git-free temp directory; found {} ({test})",
                    dot.display()
                );
                assert!(std::env::var_os("CI").is_none(), "{message}");
                core::say(&format!("skipped: {message}"));
                return None;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("could not check {} for {test}: {e}", dot.display()),
        }
    }
    Some(path)
}

pub fn binary_missing(base: &Path, setup: &str) {
    let scratch = crate::fixture::Scratch::new(base, "binary-missing").unwrap();
    let cwd = &scratch.path;
    if setup == "no-repo" {
        if outside_git("adapter_binary_missing_no_repo", cwd).is_none() {
            return;
        }
    } else {
        let output = Command::new("git")
            .args(["init", "--quiet", "--initial-branch=master"])
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let state = cwd.join(".git/adlc-next/runs/T-01J0000000000000000000000A/state.json");
        if setup == "open-run" {
            std::fs::create_dir_all(state.parent().unwrap()).unwrap();
            std::fs::write(state, r#"{"status":"open"}"#).unwrap();
        } else if setup == "unreadable-run" {
            std::fs::create_dir_all(state).unwrap();
        }
    }
    let cases: Vec<_> = crate::vectors::load("adapter/binary-missing.jsonl")
        .unwrap()
        .into_iter()
        .filter(|case| case.value["setup"].as_str().unwrap_or("open-run") == setup)
        .collect();
    assert!(!cases.is_empty(), "no vectors for {setup}");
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
    assert_eq!(replies.len(), cases.len());
    let failures: Vec<_> = cases
        .iter()
        .zip(&replies)
        .filter(|(case, reply)| reply["decision"] != case.get("expect")["decision"])
        .map(|(case, reply)| (case.id(), &case.get("expect")["decision"], reply))
        .collect();
    assert!(
        failures.is_empty(),
        "unexpected decisions (id, expected, reply): {failures:?}"
    );
    for (case, reply) in cases.iter().zip(replies) {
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
