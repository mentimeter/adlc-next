use crate::support;

use adlc_models::{ApiKey, GatewayProvider, stub::Stub};
use serde_json::{Value, json};
use std::{ffi::OsStr, io::Write, process::Stdio};

#[test]
fn binary_commands_remove_provider_settings_before_explicit_overrides() {
    let mut command = support::command();
    for name in [
        ApiKey::ENV,
        GatewayProvider::BASE_ENV,
        GatewayProvider::CURL_ENV,
    ] {
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == name && value.is_none())
        );
    }
    let stub = Stub::start(vec![]);
    let url = stub.url();
    command.env(GatewayProvider::BASE_ENV, &url);
    assert!(command.get_envs().any(|(key, value)| key == GatewayProvider::BASE_ENV && value == Some(OsStr::new(&url))));
}

#[test]
fn signals_conformance_is_pure_with_a_configured_provider() {
    let repo = support::scratch_repo("signals-conformance-offline");
    let stub = Stub::start(vec![]);
    let mut child = support::command()
        .args(["conformance", "signals"])
        .current_dir(&repo)
        .env(ApiKey::ENV, ["synthetic", "key"].join("-"))
        .env(GatewayProvider::BASE_ENV, stub.url())
        .env(GatewayProvider::CURL_ENV, repo.join("must-not-run-curl"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"id":"offline","phase":"request","request":"Edit README.md","judge":{"verdicts":[
        {"signal":"behavior-change","verdict":"none","reason":"docs"},
        {"signal":"unclear-request","verdict":"none","reason":"clear"}
    ]}});
    writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["signals"], json!([]));
    assert_eq!(
        reply["judgeAsked"],
        json!(["behavior-change", "unclear-request"])
    );
    assert!(stub.requests().is_empty());
    assert!(!repo.join(".git/adlc-next").exists());
}
