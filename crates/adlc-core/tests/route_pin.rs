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

#[test]
fn a_run_refuses_a_curl_proxy_ca_or_gh_login_that_changed_after_start() {
    let repo = scratch_repo("route-pin-transport");
    let key = ["synthetic", "gateway", "key"].join("-");
    let started_with = [("AI_GATEWAY_API_KEY", key.as_str())];
    let (code, started) = run(&repo, &["start", "Export rows"], &started_with);
    assert_eq!(code, 0, "{started}");

    // An own curl placed before every folder of the search path.
    let own = repo.join(".git").join("own-bin");
    std::fs::create_dir_all(&own).unwrap();
    let curl = own.join(if cfg!(windows) { "curl.exe" } else { "curl" });
    std::fs::write(&curl, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let earlier =
        std::env::join_paths(std::iter::once(own.clone()).chain(std::env::split_paths(&path)))
            .unwrap()
            .into_string()
            .unwrap();
    let own_dir = own.to_str().unwrap();
    for (extra, name) in [
        (("PATH", earlier.as_str()), "curl-program"),
        (("HTTPS_PROXY", "http://127.0.0.1:9"), "HTTPS_PROXY"),
        (("CURL_CA_BUNDLE", own_dir), "CURL_CA_BUNDLE"),
        (("SSL_CERT_DIR", own_dir), "SSL_CERT_DIR"),
        (("XDG_CONFIG_HOME", own_dir), "XDG_CONFIG_HOME"),
    ] {
        let env = [started_with[0], extra];
        for op in ["next", "done"] {
            let (code, reply) = run(&repo, &[op], &env);
            assert_ne!(code, 0, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "route-changed", "{op}: {reply}");
            assert!(
                reply["refusal"]["message"].as_str().unwrap().contains(name),
                "{op}: {reply}"
            );
        }
    }
    // The start values pass the pin.
    let (_, reply) = run(&repo, &["next"], &started_with);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
}

#[test]
fn a_run_survives_new_proxy_credentials_and_refuses_a_new_proxy_address() {
    let repo = scratch_repo("route-pin-proxy");
    let key = ["synthetic", "gateway", "key"].join("-");
    // The token is built at run time, so no file holds a credential-shaped string.
    let proxy = |token: &str, address: &str| {
        format!(
            "http://agent:{}@{address}",
            ["synthetic", "proxy", token].join("-")
        )
    };
    let started = proxy("one", "127.0.0.1:9");
    let (code, reply) = run(
        &repo,
        &["start", "Export rows"],
        &[("AI_GATEWAY_API_KEY", &key), ("HTTPS_PROXY", &started)],
    );
    assert_eq!(code, 0, "{reply}");
    let state = std::fs::read_to_string(
        repo.join(".git/adlc-next/runs")
            .join(reply["run"].as_str().unwrap())
            .join("state.json"),
    )
    .unwrap();
    assert!(
        !state.contains("synthetic-proxy"),
        "the run state must not hold the proxy token"
    );

    // The platform rotates the proxy credentials during a wait.
    let rotated = proxy("two", "127.0.0.1:9");
    let (_, reply) = run(
        &repo,
        &["next"],
        &[("AI_GATEWAY_API_KEY", &key), ("HTTPS_PROXY", &rotated)],
    );
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");

    for (address, part) in [
        ("127.0.0.1:10", "HTTPS_PROXY (port)"),
        ("127.0.0.2:9", "HTTPS_PROXY (host)"),
    ] {
        let moved = proxy("one", address);
        for op in ["next", "done"] {
            let (code, reply) = run(
                &repo,
                &[op],
                &[("AI_GATEWAY_API_KEY", &key), ("HTTPS_PROXY", &moved)],
            );
            assert_ne!(code, 0, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "route-changed", "{op}: {reply}");
            let text = reply["refusal"].to_string();
            assert!(text.contains(part), "{op}: {reply}");
            assert!(!text.contains("synthetic"), "{op}: {reply}");
        }
    }
}
