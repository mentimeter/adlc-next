//! Contract §8, "Route variables": a run refuses route variables that changed after start.

mod support;

use serde_json::Value;
use std::path::Path;
use support::scratch_repo;

/// Runs `adlc-next args` in `repo` with `env`; returns the exit code and the parsed reply.
fn run(repo: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, Value) {
    let mut command = support::command();
    command
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env(adlc_core::routes::TEST_PIN_ENV, "1")
        .args(args)
        .current_dir(repo);
    for (name, value) in env {
        command.env(name, value);
    }
    let out = command.output().expect("cannot run adlc-next");
    let code = out.status.code().expect("exit code");
    let reply = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (code, reply)
}

#[test]
fn a_run_refuses_route_variables_that_changed_after_start() {
    let repo = scratch_repo("route-pin");
    let key = ["synthetic", "gateway", "key"].join("-");
    let started_with = [("AI_GATEWAY_API_KEY", key.as_str())];
    let (code, started) = run(&repo, &["start", "Export rows"], &started_with);
    assert_eq!(code, 0, "{started}");
    let state = std::fs::read_to_string(
        repo.join(".git/adlc-next/runs")
            .join(started["run"].as_str().unwrap())
            .join("state.json"),
    )
    .unwrap();
    assert!(!state.contains(&key), "the run state must not hold the key");

    let own_curl = repo.join("own-curl");
    let own_curl = own_curl.to_str().unwrap();
    for (env, name) in [
        // The agent's own curl program.
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_CURL", own_curl),
            ],
            "ADLC_CURL",
        ),
        // A local stand-in for the gateway.
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_AI_GATEWAY_URL", "https://127.0.0.1:9/v1"),
            ],
            "ADLC_AI_GATEWAY_URL",
        ),
        // A dropped key, which would move review to the harness route.
        (vec![], "AI_GATEWAY_API_KEY"),
        // Programs that were unset at start stay unset.
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_NEXT_CARGO_TEST_WRAPPER", own_curl),
            ],
            "ADLC_NEXT_CARGO_TEST_WRAPPER",
        ),
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_NEXT_NOTIFIER", own_curl),
            ],
            "ADLC_NEXT_NOTIFIER",
        ),
    ] {
        for op in ["next", "done"] {
            let (code, reply) = run(&repo, &[op], &env);
            assert_ne!(code, 0, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "route-changed", "{op}: {reply}");
            assert!(
                reply["refusal"]["message"].as_str().unwrap().contains(name),
                "{op}: {reply}"
            );
        }
        // Status stays open, so the person can see and stop the run.
        let (code, reply) = run(&repo, &["status"], &env);
        assert_eq!(code, 0, "{reply}");
    }
    // The start values pass the pin.
    let (_, reply) = run(&repo, &["next"], &started_with);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
}

#[test]
fn a_test_build_pins_only_when_the_test_asks() {
    let repo = scratch_repo("route-pin-off");
    let out = support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(["start", "Export rows"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let (_, reply) = run(&repo, &["next"], &[("ADLC_CURL", "/tmp/own-curl")]);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
}
